// SPDX-License-Identifier: Apache-2.0
// provenance: wine-port dlls/d3d9/tests/stateblock.c dlls/d3d9/tests/device.c
// A port of Wine's state block tests.
// Wine 12.0-rc1 dlls/d3d9/tests/stateblock.c:
//   Copyright (C) 2005 Henri Verbeet
//   Copyright (C) 2006 Ivan Gyurdiev
// Wine 12.0-rc1 dlls/d3d9/tests/device.c:
//   Copyright (C) 2006 Ivan Gyurdiev
//   Copyright (C) 2006 Vitaliy Margolen
//   Copyright (C) 2006 Chris Robinson
//   Copyright 2006-2008, 2010-2011, 2013 Stefan Dösinger for CodeWeavers
//   Copyright 2005, 2006, 2007 Henri Verbeet
//   Copyright 2013-2014 Henri Verbeet for CodeWeavers
//   Copyright (C) 2008 Rico Schüller
// provenance-file: wine-data wine-12.0-rc1 dlls/d3d9/tests/stateblock.c, dlls/d3d9/tests/device.c (ported test framework and event chains)

//! State blocks against Wine's own checks: dlls/d3d9/tests/stateblock.c test_state_management
//! (its event chains over shader constants, lights, transforms, render states and resources,
//! with what D3DSBT_ALL, VERTEXSTATE and PIXELSTATE blocks hold), and the state block checks of
//! dlls/d3d9/tests/device.c (test_begin_end_state_block, test_vdecl_apply,
//! test_shader_constant_stateblock-style constants, test_refcount's, the stream and index
//! buffer recording check). Then the interaction with Reset and a lost device (gpuloss).
//! Not ported: the two render target switch chains (they need CreateAdditionalSwapChain's back
//! buffers: render targets aren't state block state either way).
//!
//! Objects are stand-ins in the device's table (a reference each, the test's), so every
//! reference a block or the device takes is counted: at the end each is back to the test's one.

use super::*;
use crate::test_util::{context, in_own_process};

const DEV: u32 = 0xf800;
const DECL: u32 = 0xf900;
const VS: u32 = 0xf904;
const PS: u32 = 0xf908;
const IB: u32 = 0xf90c;
/// 16 vertex buffers (MaxStreams), then 8 textures (MaxTextureBlendStages).
const VB0: u32 = 0xfa00;
const TEX0: u32 = 0xfb00;
const STREAMS: u32 = 16;
const TEXTURES: u32 = 8;
/// Guest scratch memory for arguments and results.
const BUF: u32 = 0x2000;
const OUT: u32 = 0x3000;

const D3DTS_VIEW: u32 = 2;
const D3DTS_PROJECTION: u32 = 3;
const D3DTS_TEXTURE0: u32 = 16;

/// A device in its initial state, a heap for the state block objects, and the stand-ins.
fn setup() -> Context {
    let mut ctx = context();
    kernel32::init_state(0, 0..0);
    kernel32::lock().process_heap = crate::Heap::new(0x9000, 0x6000);
    // The vtable is the exports' (com::new_object looks them up in the program's layout,
    // which a unit test has none of): any address will do, nothing calls through it here.
    unsafe {
        IDirect3DStateBlock9::VTABLE = crate::test_util::RET;
        // SetFVF's declaration (fvf_declaration, from conformance-fixes) is a new object too.
        IDirect3DVertexDeclaration9::VTABLE = crate::test_util::RET;
    }
    let mut st = lock();
    *st = State::default();
    reset_states(&mut st, true, 640, 480);
    st.device = DEV;
    let mut add = |o: u32, kind: Kind| {
        st.objects.insert(
            o,
            Object {
                refs: 1,
                kind: Some(kind),
                ..Default::default()
            },
        );
    };
    add(DEV, Kind::Device);
    add(DECL, Kind::VertexDeclaration);
    add(VS, Kind::VertexShader);
    add(PS, Kind::PixelShader);
    add(IB, Kind::IndexBuffer);
    for i in 0..STREAMS {
        add(VB0 + 4 * i, Kind::VertexBuffer);
    }
    for i in 0..TEXTURES {
        add(TEX0 + 4 * i, Kind::Texture);
    }
    drop(st);
    ctx
}

fn refs(o: u32) -> u32 {
    lock().objects.get(&o).map_or(0, |o| o.refs)
}

/// The device's own references (bindings, state blocks): not the program's count.
fn binds(o: u32) -> u32 {
    lock().objects.get(&o).map_or(0, |o| o.binds)
}

/// Every stand-in is back to the test's one reference.
fn assert_no_refs_left(what: &str) {
    let mut all = vec![DEV, DECL, VS, PS, IB];
    all.extend((0..STREAMS).map(|i| VB0 + 4 * i));
    all.extend((0..TEXTURES).map(|i| TEX0 + 4 * i));
    for o in all {
        assert_eq!(refs(o), 1, "{what}: object {o:#x} has references left");
    }
}

/// A Get* that hands out an object (with a reference, which the caller drops as Wine's tests
/// do).
fn got_object(ctx: &mut Context, hr: u32) -> u32 {
    assert_eq!(hr, S_OK);
    let o = ctx.memory.read::<u32>(OUT);
    if o != 0 {
        release(ctx, o);
    }
    o
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Data {
    Default,
    Initial,
    TestIn,
    All,
    Vertex,
    Pixel,
}

const QUIRK_RECORDED_VDECL_CAPTURE: u32 = 1;
const QUIRK_STREAM_OFFSET_NOT_UPDATED: u32 = 2;

trait StateTest {
    fn apply(&self, ctx: &mut Context, d: Data);
    fn check(&self, ctx: &mut Context, d: Data, at: &str, quirk: u32);
}

// ---- shader constants (stateblock.c shader_constant_*) ----

struct Constants {
    ps: bool,
}

/// (int, float, 4 bools) at register 0.
type ConstData = ([i32; 4], [f32; 4], [u32; 4]);
const CONST_DEFAULT: ConstData = ([0; 4], [0.0; 4], [0; 4]);
const CONST_TEST: ConstData = (
    [
        0xdead_0000u32 as i32,
        0xdead_0001u32 as i32,
        0xdead_0002u32 as i32,
        0xdead_0003u32 as i32,
    ],
    [5.0, 6.0, 7.0, 8.0],
    [1, 0, 0, 1],
);

impl Constants {
    fn data(&self, d: Data) -> ConstData {
        match d {
            Data::Default | Data::Initial => CONST_DEFAULT,
            Data::TestIn | Data::All => CONST_TEST,
            Data::Vertex if !self.ps => CONST_TEST,
            Data::Pixel if self.ps => CONST_TEST,
            Data::Vertex | Data::Pixel => CONST_DEFAULT,
        }
    }
}

impl StateTest for Constants {
    fn apply(&self, ctx: &mut Context, d: Data) {
        use IDirect3DDevice9 as D;
        let (i, f, b) = self.data(d);
        ctx.memory.write(BUF, i);
        ctx.memory.write(BUF + 16, f);
        ctx.memory.write(BUF + 32, b);
        let hr = if self.ps {
            [
                D::SetPixelShaderConstantI(ctx, DEV, 0, BUF, 1),
                D::SetPixelShaderConstantF(ctx, DEV, 0, BUF + 16, 1),
                D::SetPixelShaderConstantB(ctx, DEV, 0, BUF + 32, 4),
            ]
        } else {
            [
                D::SetVertexShaderConstantI(ctx, DEV, 0, BUF, 1),
                D::SetVertexShaderConstantF(ctx, DEV, 0, BUF + 16, 1),
                D::SetVertexShaderConstantB(ctx, DEV, 0, BUF + 32, 4),
            ]
        };
        assert_eq!(hr, [S_OK; 3]);
    }
    fn check(&self, ctx: &mut Context, d: Data, at: &str, _quirk: u32) {
        use IDirect3DDevice9 as D;
        let hr = if self.ps {
            [
                D::GetPixelShaderConstantI(ctx, DEV, 0, OUT, 1),
                D::GetPixelShaderConstantF(ctx, DEV, 0, OUT + 16, 1),
                D::GetPixelShaderConstantB(ctx, DEV, 0, OUT + 32, 4),
            ]
        } else {
            [
                D::GetVertexShaderConstantI(ctx, DEV, 0, OUT, 1),
                D::GetVertexShaderConstantF(ctx, DEV, 0, OUT + 16, 1),
                D::GetVertexShaderConstantB(ctx, DEV, 0, OUT + 32, 4),
            ]
        };
        assert_eq!(hr, [S_OK; 3]);
        let got: ConstData = (
            ctx.memory.read(OUT),
            ctx.memory.read(OUT + 16),
            ctx.memory.read(OUT + 32),
        );
        assert_eq!(
            got,
            self.data(d),
            "{at}: {} constants",
            if self.ps { "ps" } else { "vs" }
        );
    }
}

// ---- lights (stateblock.c light_*) ----

struct Lights;

/// (D3DLIGHT9, enabled) as set; checks expect 128 for an enabled light.
fn light_data(d: Data) -> ([u32; 26], u32) {
    match d {
        Data::TestIn | Data::All | Data::Vertex => {
            let f = |v: f32| v.to_bits();
            let mut l = [0u32; 26];
            l[0] = 1; // D3DLIGHT_POINT
            for k in 0..4 {
                l[1 + k] = f(2.0);
                l[5 + k] = f(3.0);
                l[9 + k] = f(4.0);
            }
            for k in 0..3 {
                l[13 + k] = f(5.0);
                l[16 + k] = f(6.0);
            }
            for (k, v) in [7.0, 8.0, 9.0, 10.0, 11.0, 12.0, 13.0]
                .into_iter()
                .enumerate()
            {
                l[19 + k] = f(v);
            }
            (l, 1)
        }
        _ => (stateblock::default_light(), 0),
    }
}

impl StateTest for Lights {
    fn apply(&self, ctx: &mut Context, d: Data) {
        let (l, on) = light_data(d);
        ctx.memory.write(BUF, l);
        assert_eq!(IDirect3DDevice9::SetLight(ctx, DEV, 0, BUF), S_OK);
        assert_eq!(IDirect3DDevice9::LightEnable(ctx, DEV, 0, on), S_OK);
    }
    fn check(&self, ctx: &mut Context, d: Data, at: &str, _quirk: u32) {
        let poison = [0x1337_c0deu32; 26];
        ctx.memory.write(OUT, poison);
        ctx.memory.write::<u32>(OUT + 0x100, 0x1337_c0de);
        let on = IDirect3DDevice9::GetLightEnable(ctx, DEV, 0, OUT + 0x100);
        let get = IDirect3DDevice9::GetLight(ctx, DEV, 0, OUT);
        if d == Data::Initial {
            // No light 0 yet: both D3DERR_INVALIDCALL, the poison untouched.
            assert_eq!((on, get), (D3DERR_INVALIDCALL, D3DERR_INVALIDCALL), "{at}");
            assert_eq!(ctx.memory.read::<[u32; 26]>(OUT), poison, "{at}");
            return;
        }
        assert_eq!((on, get), (S_OK, S_OK), "{at}");
        let (l, enabled) = light_data(d);
        assert_eq!(ctx.memory.read::<[u32; 26]>(OUT), l, "{at}: light");
        assert_eq!(
            ctx.memory.read::<u32>(OUT + 0x100),
            if enabled != 0 { 128 } else { 0 },
            "{at}: enabled"
        );
    }
}

// ---- transforms (stateblock.c transform_*): D3DSBT_ALL only ----

struct Transforms;

const TRANSFORM_STATES: [u32; 6] = [
    D3DTS_VIEW,
    D3DTS_PROJECTION,
    D3DTS_TEXTURE0,
    D3DTS_TEXTURE0 + 7,
    256,
    511,
];

fn transform_data(d: Data, k: usize) -> [f32; 16] {
    match d {
        Data::TestIn | Data::All => std::array::from_fn(|i| (k * 16 + i) as f32 * 1.5 - 7.25),
        _ => IDENTITY,
    }
}

impl StateTest for Transforms {
    fn apply(&self, ctx: &mut Context, d: Data) {
        for (k, t) in TRANSFORM_STATES.into_iter().enumerate() {
            ctx.memory.write(BUF, transform_data(d, k));
            assert_eq!(IDirect3DDevice9::SetTransform(ctx, DEV, t, BUF), S_OK);
        }
    }
    fn check(&self, ctx: &mut Context, d: Data, at: &str, _quirk: u32) {
        for (k, t) in TRANSFORM_STATES.into_iter().enumerate() {
            assert_eq!(IDirect3DDevice9::GetTransform(ctx, DEV, t, OUT), S_OK);
            assert_eq!(
                ctx.memory.read::<[f32; 16]>(OUT),
                transform_data(d, k),
                "{at}: transform {t}"
            );
        }
    }
}

// ---- render states (stateblock.c render_state_*) ----

/// The test's render_state_indices.
const RS_INDICES: [u32; 103] = [
    7, 8, 9, 14, 15, 16, 19, 20, 22, 23, 24, 25, 26, 27, 28, 29, 34, 35, 36, 37, 38, 48, 52, 53,
    54, 55, 56, 57, 58, 59, 60, 128, 129, 130, 131, 132, 133, 134, 135, 136, 137, 139, 140, 141,
    142, 143, 145, 146, 147, 148, 151, 152, 154, 155, 156, 157, 158, 159, 160, 161, 162, 163, 165,
    166, 167, 168, 170, 171, 172, 173, 174, 175, 176, 178, 179, 180, 181, 182, 183, 184, 185, 186,
    187, 188, 189, 190, 191, 192, 193, 194, 195, 198, 199, 200, 201, 202, 203, 204, 205, 206, 207,
    208, 209,
];
/// The test's states_vertex and states_pixel (what Windows' VERTEXSTATE and PIXELSTATE blocks
/// hold).
const RS_VERTEX: [u32; 45] = [
    9, 22, 28, 29, 34, 35, 36, 37, 38, 48, 136, 137, 139, 140, 141, 142, 143, 145, 146, 147, 148,
    151, 152, 154, 155, 156, 157, 158, 159, 160, 161, 162, 163, 166, 167, 170, 172, 173, 178, 179,
    180, 181, 182, 183, 184,
];
const RS_PIXEL: [u32; 60] = [
    7, 8, 9, 14, 15, 16, 19, 20, 23, 24, 25, 26, 27, 36, 37, 38, 52, 53, 54, 55, 56, 57, 58, 59,
    60, 128, 129, 130, 131, 132, 133, 134, 135, 168, 171, 174, 175, 176, 185, 186, 187, 188, 190,
    191, 192, 193, 194, 195, 198, 199, 200, 201, 202, 203, 204, 205, 206, 207, 208, 209,
];

struct RenderStates {
    defaults: Vec<u32>,
}

impl RenderStates {
    fn value(&self, d: Data, rs: u32) -> u32 {
        let test = 0x4000 + rs;
        let default = self.defaults[rs as usize];
        match d {
            Data::Default | Data::Initial => default,
            Data::TestIn | Data::All => test,
            Data::Vertex if RS_VERTEX.contains(&rs) => test,
            Data::Pixel if RS_PIXEL.contains(&rs) => test,
            Data::Vertex | Data::Pixel => default,
        }
    }
}

impl StateTest for RenderStates {
    fn apply(&self, ctx: &mut Context, d: Data) {
        for rs in RS_INDICES {
            assert_eq!(
                IDirect3DDevice9::SetRenderState(ctx, DEV, rs, self.value(d, rs)),
                S_OK
            );
        }
    }
    fn check(&self, ctx: &mut Context, d: Data, at: &str, _quirk: u32) {
        for rs in RS_INDICES {
            assert_eq!(IDirect3DDevice9::GetRenderState(ctx, DEV, rs, OUT), S_OK);
            assert_eq!(
                ctx.memory.read::<u32>(OUT),
                self.value(d, rs),
                "{at}: render state {rs}"
            );
        }
    }
}

// ---- resources (stateblock.c resource_*) ----

struct Resources;

#[derive(Debug, PartialEq)]
struct ResourceData {
    decl: u32,
    vs: u32,
    ps: u32,
    ib: u32,
    vb: u32,
    offset: u32,
    stride: u32,
    tex: u32,
}

fn resource_data(d: Data) -> ResourceData {
    let none = ResourceData {
        decl: 0,
        vs: 0,
        ps: 0,
        ib: 0,
        vb: 0,
        offset: 0,
        stride: 0,
        tex: 0,
    };
    match d {
        Data::TestIn | Data::All => ResourceData {
            decl: DECL,
            vs: VS,
            ps: PS,
            ib: IB,
            vb: VB0,
            offset: 4,
            stride: 64,
            tex: TEX0,
        },
        Data::Vertex => ResourceData {
            decl: DECL,
            vs: VS,
            ..none
        },
        Data::Pixel => ResourceData { ps: PS, ..none },
        Data::Default | Data::Initial => none,
    }
}

/// Stream i's or texture i's stand-in, from the data's first.
fn nth(first: u32, i: u32) -> u32 {
    if first == 0 { 0 } else { first + 4 * i }
}

impl StateTest for Resources {
    fn apply(&self, ctx: &mut Context, d: Data) {
        use IDirect3DDevice9 as D;
        let r = resource_data(d);
        assert_eq!(D::SetVertexDeclaration(ctx, DEV, r.decl), S_OK);
        assert_eq!(D::SetVertexShader(ctx, DEV, r.vs), S_OK);
        assert_eq!(D::SetPixelShader(ctx, DEV, r.ps), S_OK);
        assert_eq!(D::SetIndices(ctx, DEV, r.ib), S_OK);
        for i in 0..STREAMS {
            // Wine's stateblock.c: "Use a non NULL vertex buffer to really set offset and
            // stride and avoid leftover values" (SetStreamSource(NULL) keeps the old ones).
            if nth(r.vb, i) == 0 {
                assert_eq!(
                    D::SetStreamSource(ctx, DEV, i, VB0, r.offset, r.stride),
                    S_OK
                );
            }
            assert_eq!(
                D::SetStreamSource(ctx, DEV, i, nth(r.vb, i), r.offset, r.stride),
                S_OK
            );
        }
        for i in 0..TEXTURES {
            assert_eq!(D::SetTexture(ctx, DEV, i, nth(r.tex, i)), S_OK);
        }
    }
    fn check(&self, ctx: &mut Context, d: Data, at: &str, quirk: u32) {
        use IDirect3DDevice9 as D;
        let r = resource_data(d);
        let hr = D::GetVertexDeclaration(ctx, DEV, OUT);
        let decl = got_object(ctx, hr);
        if quirk & QUIRK_RECORDED_VDECL_CAPTURE != 0 {
            assert_eq!(decl, DECL, "{at}: declaration");
        } else {
            assert_eq!(decl, r.decl, "{at}: declaration");
        }
        let hr = D::GetVertexShader(ctx, DEV, OUT);
        assert_eq!(got_object(ctx, hr), r.vs, "{at}: vertex shader");
        let hr = D::GetPixelShader(ctx, DEV, OUT);
        assert_eq!(got_object(ctx, hr), r.ps, "{at}: pixel shader");
        let hr = D::GetIndices(ctx, DEV, OUT);
        assert_eq!(got_object(ctx, hr), r.ib, "{at}: index buffer");
        let offset = if quirk & QUIRK_STREAM_OFFSET_NOT_UPDATED != 0 {
            0
        } else {
            r.offset
        };
        for i in 0..STREAMS {
            let hr = D::GetStreamSource(ctx, DEV, i, OUT, OUT + 4, OUT + 8);
            let (o, s) = (
                ctx.memory.read::<u32>(OUT + 4),
                ctx.memory.read::<u32>(OUT + 8),
            );
            assert_eq!(got_object(ctx, hr), nth(r.vb, i), "{at}: stream {i}");
            assert_eq!(
                (o, s),
                (offset, r.stride),
                "{at}: stream {i} offset, stride"
            );
        }
        for i in 0..TEXTURES {
            let hr = D::GetTexture(ctx, DEV, i, OUT);
            assert_eq!(got_object(ctx, hr), nth(r.tex, i), "{at}: texture {i}");
        }
    }
}

// ---- the event machine (stateblock.c execute_test_chain) ----

#[derive(Clone, Copy, Debug)]
enum Event {
    Nothing,
    CreateAll,
    CreateVertex,
    CreatePixel,
    Begin,
    End,
    Release,
    /// Apply, then release (stateblock.c apply_stateblock).
    Apply,
    Capture,
}

fn run_event(ctx: &mut Context, e: Event, sb: &mut u32) {
    use IDirect3DDevice9 as D;
    let create = |ctx: &mut Context, ty, sb: &mut u32| {
        assert_eq!(D::CreateStateBlock(ctx, DEV, ty, OUT), S_OK);
        *sb = ctx.memory.read(OUT);
    };
    match e {
        Event::Nothing => {}
        Event::CreateAll => create(ctx, stateblock::D3DSBT_ALL, sb),
        Event::CreateVertex => create(ctx, stateblock::D3DSBT_VERTEXSTATE, sb),
        Event::CreatePixel => create(ctx, stateblock::D3DSBT_PIXELSTATE, sb),
        Event::Begin => assert_eq!(D::BeginStateBlock(ctx, DEV), S_OK),
        Event::End => {
            assert_eq!(D::EndStateBlock(ctx, DEV, OUT), S_OK);
            *sb = ctx.memory.read(OUT);
        }
        Event::Release => {
            IDirect3DStateBlock9::Release(ctx, *sb);
        }
        Event::Apply => {
            assert_eq!(IDirect3DStateBlock9::Apply(ctx, *sb), S_OK);
            IDirect3DStateBlock9::Release(ctx, *sb);
        }
        Event::Capture => assert_eq!(IDirect3DStateBlock9::Capture(ctx, *sb), S_OK),
    }
}

fn execute_chain(
    ctx: &mut Context,
    tests: &[Box<dyn StateTest>],
    name: &str,
    chain: &[(Event, Option<Data>, Option<Data>, u32)],
) {
    let mut sb = 0;
    for (j, &(event, check, apply, quirk)) in chain.iter().enumerate() {
        run_event(ctx, event, &mut sb);
        let at = format!("{name} event {j} ({event:?})");
        if let Some(d) = check {
            for t in tests {
                t.check(ctx, d, &at, quirk);
            }
        }
        if let Some(d) = apply {
            for t in tests {
                t.apply(ctx, d);
            }
        }
    }
    for t in tests {
        t.apply(ctx, Data::Default);
    }
}

/// stateblock.c test_state_management: every chain but the render target switch ones.
#[test]
fn state_management() {
    in_own_process(concat!(module_path!(), "::state_management"), || {
        use Data::*;
        use Event::*;
        let mut ctx = setup();
        let defaults = (*lock().render_states).clone();
        let tests: Vec<Box<dyn StateTest>> = vec![
            Box::new(Constants { ps: false }),
            Box::new(Constants { ps: true }),
            Box::new(Lights),
            Box::new(Transforms),
            Box::new(RenderStates { defaults }),
            Box::new(Resources),
        ];
        let n: Option<Data> = Option::None;
        let chains: Vec<(&str, Vec<(Event, Option<Data>, Option<Data>, u32)>)> = vec![
            ("read", vec![(Event::Nothing, Some(Initial), n, 0)]),
            (
                "write_read",
                vec![
                    (Event::Nothing, n, Some(TestIn), 0),
                    (Event::Nothing, Some(All), n, 0),
                ],
            ),
            (
                "abort_stateblock",
                vec![
                    (Begin, n, Some(TestIn), 0),
                    (End, n, n, 0),
                    (Release, Some(Default), n, 0),
                ],
            ),
            (
                "apply_stateblock",
                vec![
                    (Begin, n, Some(TestIn), 0),
                    (End, n, n, 0),
                    (Apply, Some(All), n, 0),
                ],
            ),
            (
                "capture_reapply_stateblock",
                vec![
                    (Begin, n, Some(TestIn), 0),
                    (End, n, Some(Default), 0),
                    (Capture, Some(Default), Some(TestIn), 0),
                    (Capture, Some(All), Some(Default), 0),
                    (
                        Apply,
                        Some(All),
                        Some(Default),
                        QUIRK_RECORDED_VDECL_CAPTURE,
                    ),
                ],
            ),
            (
                "create_stateblock_capture_apply_all",
                vec![
                    (CreateAll, Some(Default), Some(TestIn), 0),
                    (Capture, Some(All), Some(Default), 0),
                    (Apply, Some(All), n, QUIRK_STREAM_OFFSET_NOT_UPDATED),
                ],
            ),
            (
                "create_stateblock_apply_all",
                vec![
                    (Event::Nothing, Some(Default), Some(TestIn), 0),
                    (CreateAll, Some(All), Some(Default), 0),
                    (Apply, Some(All), n, 0),
                ],
            ),
            (
                "create_stateblock_capture_apply_vertex",
                vec![
                    (CreateVertex, Some(Default), Some(TestIn), 0),
                    (Capture, Some(All), Some(Default), 0),
                    (Apply, Some(Vertex), n, 0),
                ],
            ),
            (
                "create_stateblock_apply_vertex",
                vec![
                    (Event::Nothing, Some(Default), Some(TestIn), 0),
                    (CreateVertex, Some(All), Some(Default), 0),
                    (Apply, Some(Vertex), n, 0),
                ],
            ),
            (
                "create_stateblock_capture_apply_pixel",
                vec![
                    (CreatePixel, Some(Default), Some(TestIn), 0),
                    (Capture, Some(All), Some(Default), 0),
                    (Apply, Some(Pixel), n, 0),
                ],
            ),
            (
                "create_stateblock_apply_pixel",
                vec![
                    (Event::Nothing, Some(Default), Some(TestIn), 0),
                    (CreatePixel, Some(All), Some(Default), 0),
                    (Apply, Some(Pixel), n, 0),
                ],
            ),
        ];
        for (name, chain) in &chains {
            execute_chain(&mut ctx, &tests, name, chain);
        }
        assert!(lock().stateblocks.is_empty(), "a block wasn't freed");
        assert_no_refs_left("after the chains");
    });
}

/// device.c test_begin_end_state_block: recording's rules, and Capture/Apply/CreateStateBlock
/// refused while recording; CreateStateBlock of another type refused.
#[test]
fn begin_end_state_block() {
    in_own_process(concat!(module_path!(), "::begin_end_state_block"), || {
        use IDirect3DDevice9 as D;
        const D3DRS_LIGHTING: u32 = 137;
        let mut ctx = setup();
        let lighting = |ctx: &mut Context| {
            assert_eq!(D::GetRenderState(ctx, DEV, D3DRS_LIGHTING, OUT), S_OK);
            ctx.memory.read::<u32>(OUT)
        };
        assert_eq!(D::BeginStateBlock(&mut ctx, DEV), S_OK);
        assert_eq!(D::SetRenderState(&mut ctx, DEV, D3DRS_LIGHTING, 0), S_OK);
        ctx.memory.write::<u32>(OUT, 0xdead_beef);
        assert_eq!(D::EndStateBlock(&mut ctx, DEV, OUT), S_OK);
        let sb = ctx.memory.read::<u32>(OUT);
        assert!(sb != 0 && sb != 0xdead_beef);
        ctx.memory.write::<u32>(OUT, 0xdead_beef);
        assert_eq!(D::EndStateBlock(&mut ctx, DEV, OUT), D3DERR_INVALIDCALL);
        assert_eq!(ctx.memory.read::<u32>(OUT), 0xdead_beef);
        assert_eq!(lighting(&mut ctx), 1);

        assert_eq!(D::BeginStateBlock(&mut ctx, DEV), S_OK);
        assert_eq!(D::BeginStateBlock(&mut ctx, DEV), D3DERR_INVALIDCALL);
        assert_eq!(
            IDirect3DStateBlock9::Apply(&mut ctx, sb),
            D3DERR_INVALIDCALL
        );
        assert_eq!(
            IDirect3DStateBlock9::Capture(&mut ctx, sb),
            D3DERR_INVALIDCALL
        );
        assert_eq!(
            D::CreateStateBlock(&mut ctx, DEV, stateblock::D3DSBT_ALL, OUT),
            D3DERR_INVALIDCALL
        );
        assert_eq!(lighting(&mut ctx), 1);
        assert_eq!(D::EndStateBlock(&mut ctx, DEV, OUT), S_OK);
        let sb2 = ctx.memory.read::<u32>(OUT);
        // An empty block applies nothing.
        assert_eq!(IDirect3DStateBlock9::Apply(&mut ctx, sb2), S_OK);
        assert_eq!(lighting(&mut ctx), 1);
        // The first one holds LIGHTING off.
        assert_eq!(IDirect3DStateBlock9::Apply(&mut ctx, sb), S_OK);
        assert_eq!(lighting(&mut ctx), 0);

        for ty in [0, 4, u32::MAX] {
            assert_eq!(
                D::CreateStateBlock(&mut ctx, DEV, ty, OUT),
                D3DERR_INVALIDCALL,
                "type {ty}"
            );
        }
        IDirect3DStateBlock9::Release(&mut ctx, sb);
        IDirect3DStateBlock9::Release(&mut ctx, sb2);
        assert_no_refs_left("end");
    });
}

/// device.c test_refcount: a state block holds a reference on the device, created or recorded.
#[test]
fn stateblock_holds_device() {
    in_own_process(concat!(module_path!(), "::stateblock_holds_device"), || {
        use IDirect3DDevice9 as D;
        let mut ctx = setup();
        assert_eq!(
            D::CreateStateBlock(&mut ctx, DEV, stateblock::D3DSBT_ALL, OUT),
            S_OK
        );
        let sb = ctx.memory.read::<u32>(OUT);
        assert_eq!(refs(DEV), 2);
        assert_eq!(D::BeginStateBlock(&mut ctx, DEV), S_OK);
        assert_eq!(refs(DEV), 2);
        assert_eq!(D::EndStateBlock(&mut ctx, DEV, OUT), S_OK);
        let sb1 = ctx.memory.read::<u32>(OUT);
        assert_eq!(refs(DEV), 3);
        assert_eq!(IDirect3DStateBlock9::GetDevice(&mut ctx, sb, OUT), S_OK);
        assert_eq!(ctx.memory.read::<u32>(OUT), DEV);
        release(&mut ctx, DEV);
        assert_eq!(IDirect3DStateBlock9::Release(&mut ctx, sb), 0);
        assert_eq!(refs(DEV), 2);
        assert_eq!(IDirect3DStateBlock9::Release(&mut ctx, sb1), 0);
        assert_no_refs_left("end");
    });
}

/// device.c test_vdecl_apply: a recorded declaration applies; a block holding none (NULL)
/// leaves the device's.
#[test]
fn vdecl_apply() {
    in_own_process(concat!(module_path!(), "::vdecl_apply"), || {
        use IDirect3DDevice9 as D;
        let mut ctx = setup();
        let (decl1, decl2) = (DECL, VS); // any two objects will do as declarations here
        let decl = |ctx: &mut Context| {
            let hr = D::GetVertexDeclaration(ctx, DEV, OUT);
            got_object(ctx, hr)
        };
        assert_eq!(D::SetVertexDeclaration(&mut ctx, DEV, 0), S_OK);
        assert_eq!(D::BeginStateBlock(&mut ctx, DEV), S_OK);
        assert_eq!(D::SetVertexDeclaration(&mut ctx, DEV, decl1), S_OK);
        assert_eq!(D::EndStateBlock(&mut ctx, DEV, OUT), S_OK);
        let sb = ctx.memory.read::<u32>(OUT);
        assert_eq!(D::SetVertexDeclaration(&mut ctx, DEV, 0), S_OK);
        assert_eq!(IDirect3DStateBlock9::Apply(&mut ctx, sb), S_OK);
        assert_eq!(decl(&mut ctx), decl1);

        assert_eq!(D::SetVertexDeclaration(&mut ctx, DEV, 0), S_OK);
        assert_eq!(IDirect3DStateBlock9::Capture(&mut ctx, sb), S_OK);
        assert_eq!(D::SetVertexDeclaration(&mut ctx, DEV, decl2), S_OK);
        assert_eq!(IDirect3DStateBlock9::Apply(&mut ctx, sb), S_OK);
        assert_eq!(decl(&mut ctx), decl2);

        assert_eq!(D::SetVertexDeclaration(&mut ctx, DEV, decl2), S_OK);
        assert_eq!(IDirect3DStateBlock9::Capture(&mut ctx, sb), S_OK);
        assert_eq!(D::SetVertexDeclaration(&mut ctx, DEV, 0), S_OK);
        assert_eq!(IDirect3DStateBlock9::Apply(&mut ctx, sb), S_OK);
        assert_eq!(decl(&mut ctx), decl2);

        // An FVF recorded applies as the FVF (d3d9's SetFVF sets a declaration).
        assert_eq!(D::BeginStateBlock(&mut ctx, DEV), S_OK);
        assert_eq!(D::SetFVF(&mut ctx, DEV, 0x142), S_OK);
        assert_eq!(D::EndStateBlock(&mut ctx, DEV, OUT), S_OK);
        let fvf_sb = ctx.memory.read::<u32>(OUT);
        assert_eq!(IDirect3DStateBlock9::Apply(&mut ctx, fvf_sb), S_OK);
        assert_eq!(D::GetFVF(&mut ctx, DEV, OUT), S_OK);
        assert_eq!(ctx.memory.read::<u32>(OUT), 0x142);
        assert!(!lock().use_decl);

        IDirect3DStateBlock9::Release(&mut ctx, sb);
        IDirect3DStateBlock9::Release(&mut ctx, fvf_sb);
        assert_eq!(D::SetVertexDeclaration(&mut ctx, DEV, 0), S_OK);
        assert_no_refs_left("end");
    });
}

/// device.c test_shader_constant_stateblock-style: a recorded block applies only the
/// constants set while recording; recording leaves the device's alone.
#[test]
fn recorded_constants_only() {
    in_own_process(concat!(module_path!(), "::recorded_constants_only"), || {
        use IDirect3DDevice9 as D;
        let mut ctx = setup();
        let (a, b) = ([1.0f32, 2.0, 3.0, 4.0], [5.0f32, 6.0, 7.0, 8.0]);
        let get = |ctx: &mut Context, ps: bool, r: u32| {
            let hr = if ps {
                D::GetPixelShaderConstantF(ctx, DEV, r, OUT, 1)
            } else {
                D::GetVertexShaderConstantF(ctx, DEV, r, OUT, 1)
            };
            assert_eq!(hr, S_OK);
            ctx.memory.read::<[f32; 4]>(OUT)
        };
        ctx.memory.write(BUF, a);
        ctx.memory.write(BUF + 16, b);
        assert_eq!(D::SetVertexShaderConstantF(&mut ctx, DEV, 0, BUF, 1), S_OK);
        assert_eq!(D::SetPixelShaderConstantF(&mut ctx, DEV, 0, BUF, 1), S_OK);
        assert_eq!(D::BeginStateBlock(&mut ctx, DEV), S_OK);
        assert_eq!(
            D::SetVertexShaderConstantF(&mut ctx, DEV, 1, BUF + 16, 1),
            S_OK
        );
        assert_eq!(
            D::SetPixelShaderConstantF(&mut ctx, DEV, 1, BUF + 16, 1),
            S_OK
        );
        // A range past the registers is refused while recording too.
        assert_eq!(
            D::SetVertexShaderConstantF(&mut ctx, DEV, 255, BUF, 2),
            D3DERR_INVALIDCALL
        );
        assert_eq!(D::EndStateBlock(&mut ctx, DEV, OUT), S_OK);
        let sb = ctx.memory.read::<u32>(OUT);
        for ps in [false, true] {
            assert_eq!(get(&mut ctx, ps, 0), a);
            assert_eq!(get(&mut ctx, ps, 1), [0.0; 4]);
        }
        assert_eq!(IDirect3DStateBlock9::Apply(&mut ctx, sb), S_OK);
        for ps in [false, true] {
            assert_eq!(
                get(&mut ctx, ps, 0),
                a,
                "apply overwrote a register not recorded"
            );
            assert_eq!(get(&mut ctx, ps, 1), b);
        }
        IDirect3DStateBlock9::Release(&mut ctx, sb);
    });
}

/// device.c (test_draw_indexed's end): a block recorded with no stream or index buffer set
/// holds none: Capture and Apply leave the device's.
#[test]
fn streams_not_recorded_stay() {
    in_own_process(
        concat!(module_path!(), "::streams_not_recorded_stay"),
        || {
            use IDirect3DDevice9 as D;
            let mut ctx = setup();
            assert_eq!(D::BeginStateBlock(&mut ctx, DEV), S_OK);
            assert_eq!(D::EndStateBlock(&mut ctx, DEV, OUT), S_OK);
            let sb = ctx.memory.read::<u32>(OUT);
            assert_eq!(IDirect3DStateBlock9::Capture(&mut ctx, sb), S_OK);
            assert_eq!(D::SetStreamSource(&mut ctx, DEV, 0, VB0, 0, 24), S_OK);
            assert_eq!(D::SetIndices(&mut ctx, DEV, IB), S_OK);
            assert_eq!(IDirect3DStateBlock9::Apply(&mut ctx, sb), S_OK);
            let hr = D::GetStreamSource(&mut ctx, DEV, 0, OUT, OUT + 4, OUT + 8);
            let (o, s) = (
                ctx.memory.read::<u32>(OUT + 4),
                ctx.memory.read::<u32>(OUT + 8),
            );
            assert_eq!(got_object(&mut ctx, hr), VB0);
            assert_eq!((o, s), (0, 24));
            let hr = D::GetIndices(&mut ctx, DEV, OUT);
            assert_eq!(got_object(&mut ctx, hr), IB);
            // Streams past WINED3D_MAX_STREAMS are refused while recording.
            assert_eq!(D::BeginStateBlock(&mut ctx, DEV), S_OK);
            assert_eq!(
                D::SetStreamSource(&mut ctx, DEV, 16, VB0, 0, 24),
                D3DERR_INVALIDCALL
            );
            assert_eq!(D::EndStateBlock(&mut ctx, DEV, OUT), S_OK);
            let empty = ctx.memory.read::<u32>(OUT);
            IDirect3DStateBlock9::Release(&mut ctx, empty);
            IDirect3DStateBlock9::Release(&mut ctx, sb);
            assert_eq!(D::SetStreamSource(&mut ctx, DEV, 0, 0, 0, 0), S_OK);
            assert_eq!(D::SetIndices(&mut ctx, DEV, 0), S_OK);
            assert_no_refs_left("end");
        },
    );
}

/// Clip planes are device state (Wine: the index clamped to MaxUserClipPlanes), recorded and
/// applied by blocks.
#[test]
fn clip_planes_in_blocks() {
    in_own_process(concat!(module_path!(), "::clip_planes_in_blocks"), || {
        use IDirect3DDevice9 as D;
        let mut ctx = setup();
        let p = [1.0f32, 2.0, 3.0, 4.0];
        ctx.memory.write(BUF, p);
        assert_eq!(
            D::CreateStateBlock(&mut ctx, DEV, stateblock::D3DSBT_ALL, OUT),
            S_OK
        );
        let sb = ctx.memory.read::<u32>(OUT);
        assert_eq!(D::SetClipPlane(&mut ctx, DEV, 1, BUF), S_OK);
        // Past the last plane: the last one (the same slot for Get).
        assert_eq!(D::SetClipPlane(&mut ctx, DEV, 100, BUF), S_OK);
        assert_eq!(D::GetClipPlane(&mut ctx, DEV, 100, OUT), S_OK);
        assert_eq!(ctx.memory.read::<[f32; 4]>(OUT), p);
        assert_eq!(IDirect3DStateBlock9::Apply(&mut ctx, sb), S_OK);
        assert_eq!(D::GetClipPlane(&mut ctx, DEV, 1, OUT), S_OK);
        assert_eq!(ctx.memory.read::<[f32; 4]>(OUT), [0.0; 4]);
        IDirect3DStateBlock9::Release(&mut ctx, sb);
    });
}

/// A device with the back buffer and automatic depth buffer Reset needs; the
/// D3DPRESENT_PARAMETERS to Reset it with, in guest memory.
fn with_backbuffer(ctx: &mut Context) -> u32 {
    let (bb, ds) = (0x9000_0001, 0x9000_0002);
    let mut st = lock();
    st.objects.insert(
        bb,
        surface(
            640,
            480,
            D3DFMT_X8R8G8B8,
            D3DUSAGE_RENDERTARGET,
            D3DPOOL_DEFAULT,
            0,
        ),
    );
    st.objects.insert(
        ds,
        surface(
            640,
            480,
            D3DFMT_D24S8,
            D3DUSAGE_DEPTHSTENCIL,
            D3DPOOL_DEFAULT,
            0,
        ),
    );
    st.backbuffer = bb;
    st.auto_depth = ds;
    drop(st);
    let pp_at = 0x3800;
    let mut pp = [0u32; 14];
    (pp[0], pp[1], pp[2], pp[6], pp[8]) = (640, 480, D3DFMT_X8R8G8B8, 1, 1);
    (pp[9], pp[10]) = (1, D3DFMT_D24S8);
    ctx.memory.write(pp_at, pp);
    pp_at
}

/// Reset and the lost device (Wine: device.c d3d9_device_reset; gpuloss's DEVICE_STATE): state
/// blocks survive a Reset (also the one that rebuilds the backend after a lost device) and
/// still apply; Capture and Apply work while the device is lost; a Reset that fails with
/// D3DERR_DEVICELOST keeps a recording, a Reset that succeeds drops it (EndStateBlock is then
/// D3DERR_INVALIDCALL) and lets go of what it held.
#[test]
fn stateblocks_across_reset_and_lost_device() {
    in_own_process(
        concat!(module_path!(), "::stateblocks_across_reset_and_lost_device"),
        || {
            use IDirect3DDevice9 as D;
            use std::sync::atomic::Ordering;
            const D3DRS_ZFUNC: u32 = 23;
            let mut ctx = setup();
            let pp_at = with_backbuffer(&mut ctx);
            let zfunc = |ctx: &mut Context| {
                assert_eq!(D::GetRenderState(ctx, DEV, D3DRS_ZFUNC, OUT), S_OK);
                ctx.memory.read::<u32>(OUT)
            };

            // A block holding ZFUNC 2 and texture 0, made before any Reset.
            assert_eq!(D::BeginStateBlock(&mut ctx, DEV), S_OK);
            assert_eq!(D::SetRenderState(&mut ctx, DEV, D3DRS_ZFUNC, 2), S_OK);
            assert_eq!(D::SetTexture(&mut ctx, DEV, 0, TEX0), S_OK);
            assert_eq!(D::EndStateBlock(&mut ctx, DEV, OUT), S_OK);
            let sb = ctx.memory.read::<u32>(OUT);
            // The block holds it, without the program's count changing (device.c test_refcount).
            assert_eq!(refs(TEX0), 1);
            assert!(binds(TEX0) >= 1, "the block holds its texture");
            assert_eq!(D::Reset(&mut ctx, DEV, pp_at), S_OK);
            assert_eq!(zfunc(&mut ctx), 4, "Reset restores the default");
            assert_eq!(IDirect3DStateBlock9::Apply(&mut ctx, sb), S_OK);
            assert_eq!(zfunc(&mut ctx), 2, "a block survives Reset");

            // Lost: Capture and Apply still work (Wine doesn't check the device's state).
            DEVICE_STATE.store(DEVICE_LOST, Ordering::Release);
            assert_eq!(D::SetRenderState(&mut ctx, DEV, D3DRS_ZFUNC, 7), S_OK);
            assert_eq!(IDirect3DStateBlock9::Apply(&mut ctx, sb), S_OK);
            assert_eq!(zfunc(&mut ctx), 2);
            assert_eq!(D::SetRenderState(&mut ctx, DEV, D3DRS_ZFUNC, 6), S_OK);
            assert_eq!(IDirect3DStateBlock9::Capture(&mut ctx, sb), S_OK);
            // A recording through a Reset that fails (still lost) is kept.
            assert_eq!(D::BeginStateBlock(&mut ctx, DEV), S_OK);
            assert_eq!(D::SetIndices(&mut ctx, DEV, IB), S_OK);
            assert_eq!(D::Reset(&mut ctx, DEV, pp_at), D3DERR_DEVICELOST);
            assert_eq!(D::BeginStateBlock(&mut ctx, DEV), D3DERR_INVALIDCALL);
            assert_eq!(binds(IB), 1, "the recording holds its index buffer");

            // The page has a new device: Reset rebuilds the backend, drops the recording.
            DEVICE_STATE.store(DEVICE_NOT_RESET, Ordering::Release);
            assert_eq!(D::Reset(&mut ctx, DEV, pp_at), S_OK);
            assert_eq!(DEVICE_STATE.load(Ordering::Acquire), DEVICE_OK);
            assert_eq!(refs(IB), 1);
            assert_eq!(
                binds(IB),
                0,
                "the dropped recording let go of its index buffer"
            );
            assert_eq!(D::EndStateBlock(&mut ctx, DEV, OUT), D3DERR_INVALIDCALL);
            assert_eq!(zfunc(&mut ctx), 4);
            assert_eq!(IDirect3DStateBlock9::Apply(&mut ctx, sb), S_OK);
            assert_eq!(
                zfunc(&mut ctx),
                6,
                "the block took the value captured while lost"
            );
            let hr = D::GetTexture(&mut ctx, DEV, 0, OUT);
            assert_eq!(got_object(&mut ctx, hr), TEX0);

            IDirect3DStateBlock9::Release(&mut ctx, sb);
            assert_eq!(D::SetTexture(&mut ctx, DEV, 0, 0), S_OK);
            assert_no_refs_left("end");
        },
    );
}

/// Capture and Apply are real now: win32-derive no longer classifies them as builtins that
/// ignore their arguments (its "ignores" faked kind, which the export wrappers report), nor
/// BeginStateBlock, SetClipPlane or SetStreamSourceFreq.
#[test]
fn stateblock_not_faked() {
    use crate::stub_kind::NONE;
    assert_eq!(IDirect3DStateBlock9::Capture_STUB, NONE);
    assert_eq!(IDirect3DStateBlock9::Apply_STUB, NONE);
    assert_eq!(IDirect3DDevice9::BeginStateBlock_STUB, NONE);
    assert_eq!(IDirect3DDevice9::EndStateBlock_STUB, NONE);
    assert_eq!(IDirect3DDevice9::CreateStateBlock_STUB, NONE);
    assert_eq!(IDirect3DDevice9::SetClipPlane_STUB, NONE);
    assert_eq!(IDirect3DDevice9::SetStreamSourceFreq_STUB, NONE);
}

/// SetStreamSource past the 16 streams is D3DERR_INVALIDCALL whether or not a state block is
/// being recorded. Wine: dlls/wined3d/stateblock.c wined3d_stateblock_set_stream_source
/// (WINED3D_MAX_STREAMS); dlls/d3d9/tests/device.c test_set_stream_source's stream 16 check.
#[test]
fn set_stream_source_past_16_streams() {
    let mut ctx = context();
    assert_eq!(
        IDirect3DDevice9::SetStreamSource(&mut ctx, DEV, STREAMS, VB0, 0, 32),
        D3DERR_INVALIDCALL
    );
}

/// Wine's device.c test_clip_planes_limits: 2 * D3DMAXUSERCLIPPLANES planes start zero and read
/// back as set; an index at or past MaxUserClipPlanes - 1 shares the last slot (unsigned, so
/// with no planes in the caps, as on the GL backend, every index keeps its own).
#[test]
fn clip_planes_limits() {
    in_own_process(concat!(module_path!(), "::clip_planes_limits"), || {
        use IDirect3DDevice9 as D;
        let mut ctx = setup();
        let max = max_user_clip_planes();
        for j in 0..64u32 {
            ctx.memory.write(OUT, [0xffff_ffffu32; 4]);
            assert_eq!(D::GetClipPlane(&mut ctx, DEV, j, OUT), S_OK);
            assert_eq!(ctx.memory.read::<[f32; 4]>(OUT), [0.0; 4], "plane {j}");
        }
        for j in 0..64u32 {
            ctx.memory.write(BUF, [2.0f32, 8.0, 5.0, j as f32]);
            assert_eq!(D::SetClipPlane(&mut ctx, DEV, j, BUF), S_OK);
        }
        for j in 0..64u32 {
            let d = if j >= max.wrapping_sub(1) {
                63.0
            } else {
                j as f32
            };
            assert_eq!(D::GetClipPlane(&mut ctx, DEV, j, OUT), S_OK);
            assert_eq!(
                ctx.memory.read::<[f32; 4]>(OUT),
                [2.0, 8.0, 5.0, d],
                "plane {j}"
            );
        }
    });
}

/// Wine's device.c test_cursor: ShowCursor returns the previous state, hidden on a new device,
/// and changes it only once SetCursorProperties has set a cursor.
#[test]
fn show_cursor_returns_previous_state() {
    in_own_process(
        concat!(module_path!(), "::show_cursor_returns_previous_state"),
        || {
            use IDirect3DDevice9 as D;
            let mut ctx = setup();
            let mut cur = surface(32, 32, D3DFMT_A8R8G8B8, 0, D3DPOOL_SYSTEMMEM, 0);
            cur.kind = Some(Kind::Surface);
            lock().objects.insert(0x4000, cur);
            // No cursor set yet: still hidden.
            assert_eq!(D::ShowCursor(&mut ctx, DEV, 1), 0);
            assert_eq!(D::ShowCursor(&mut ctx, DEV, 1), 0);
            assert_eq!(
                D::SetCursorProperties(&mut ctx, DEV, 0, 0, 0),
                D3DERR_INVALIDCALL
            );
            assert_eq!(D::ShowCursor(&mut ctx, DEV, 1), 0);
            // The device cursor isn't drawn (the host's stays): each call says so (faked!).
            let logged = |what: &str| {
                crate::faked::snapshot()
                    .iter()
                    .any(|(_, area, w, _)| *area == "d3d9" && w.starts_with(what))
            };
            assert!(!logged("SetCursorProperties"));
            assert!(!logged("ShowCursor"));
            assert_eq!(D::SetCursorProperties(&mut ctx, DEV, 0, 0, 0x4000), S_OK);
            assert!(logged("SetCursorProperties"));
            assert_eq!(D::ShowCursor(&mut ctx, DEV, 1), 0);
            assert!(logged("ShowCursor"));
            assert_ne!(D::ShowCursor(&mut ctx, DEV, 1), 0);
            assert_ne!(D::ShowCursor(&mut ctx, DEV, 0), 0);
            assert_eq!(D::ShowCursor(&mut ctx, DEV, 0), 0);
        },
    );
}
