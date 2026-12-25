//! THESEUS_D3D9_CS phase 1b/1c: the render thread's replica of the device state (replica.rs)
//! and the deferred draws (cs::defer). One scene drawn through the d3d9 API on the GL backend
//! (EGL), in a process of its own with the flag on and with it off: the pixels are Direct3D's
//! (a Clear, a DrawPrimitiveUP and a DrawPrimitive from a vertex buffer), identical both ways,
//! and with the flag on the replica equals the game's State after every step.
// provenance: clean (expected colours from the scene's own geometry: XYZRHW vertices are
// pixel positions, D3DCLEAR_TARGET fills the viewport)

use super::*;
use crate::test_util::{context_with, in_own_process, in_own_process_output};

const A: u32 = 0x2000;
const OUT: u32 = 0x3000;
const LR: u32 = 0x3010;
const VERTS: u32 = 0x4000;
const RECT: u32 = 0x3020;

const RED: u32 = 0xffff_0000;
const GREEN: u32 = 0xff00_ff00;
const BLUE: u32 = 0xff00_00ff;
const YELLOW: u32 = 0xffff_ff00;

fn setup() -> Context {
    let ctx = context_with(0x10_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::Heap::new(0x2_0000, 0xc_0000);
    unsafe {
        IDirect3D9::VTABLE = 0x7200;
        IDirect3DDevice9::VTABLE = 0x7204;
        IDirect3DSurface9::VTABLE = 0x7208;
        IDirect3DSwapChain9::VTABLE = 0x720c;
        IDirect3DVertexBuffer9::VTABLE = 0x7210;
        let ret = crate::test_util::RET;
        IDirect3DTexture9::VTABLE = ret;
        IDirect3DVolumeTexture9::VTABLE = ret;
        IDirect3DVolume9::VTABLE = ret;
        IDirect3DVertexDeclaration9::VTABLE = ret;
        IDirect3DStateBlock9::VTABLE = ret;
    }
    ctx
}

/// A 64x64 windowed device, no depth buffer.
fn device(ctx: &mut Context) -> u32 {
    let d3d = Direct3DCreate9(ctx, 32);
    let host = crate::user32::create_host_window("t", 64, 64).to_raw();
    let mut pp = [0u32; 14];
    (pp[0], pp[1], pp[2], pp[3], pp[6], pp[8], pp[11]) = (64, 64, D3DFMT_X8R8G8B8, 1, 1, 1, 1);
    ctx.memory.write(A, pp);
    assert_eq!(
        IDirect3D9::CreateDevice(ctx, d3d, 0, 1, host, 0x40, A, OUT),
        S_OK
    );
    ctx.memory.read::<u32>(OUT)
}

/// Two D3DFVF_XYZRHW | D3DFVF_DIFFUSE triangles filling x0..x1, y0..y1 with `c`.
fn quad(x0: f32, y0: f32, x1: f32, y1: f32, c: u32) -> Vec<u8> {
    let v = |x: f32, y: f32| {
        let mut b = Vec::new();
        for f in [x, y, 0.5f32, 1.0] {
            b.extend_from_slice(&f.to_le_bytes());
        }
        b.extend_from_slice(&c.to_le_bytes());
        b
    };
    [(x0, y0), (x1, y0), (x0, y1), (x1, y0), (x1, y1), (x0, y1)]
        .iter()
        .flat_map(|&(x, y)| v(x, y))
        .collect()
}

/// The replica equals the game's State (flag on; nothing to compare with it off).
fn check_replica(ctx: &Context, step: &str) {
    let mut st = lock();
    if let Some(bad) = cs::with_replica(ctx, &mut st, |game, r| r.mismatches(game, &ctx.memory)) {
        assert!(bad.is_empty(), "after {step}: replica differs: {bad:?}");
    }
}

/// The scene: clear to red; a DrawPrimitiveUP fills the left half green; a vertex buffer quad
/// fills the top right blue, and the buffer is then rewritten yellow (after the draw was made:
/// it must not change). Returns the back buffer's 64x64 X8R8G8B8 pixels.
fn scene(cs_flag: &str) -> Vec<u32> {
    // Safety: the test's own process, before anything reads the environment.
    unsafe { std::env::set_var("THESEUS_D3D9_CS", cs_flag) };
    let mut ctx = setup();
    let ctx = &mut ctx;
    let dev = device(ctx);
    assert_eq!(cs::on(), cs_flag == "1");
    IDirect3DDevice9::SetRenderState(ctx, dev, 7, 0); // ZENABLE
    IDirect3DDevice9::SetRenderState(ctx, dev, 137, 0); // LIGHTING
    IDirect3DDevice9::SetRenderState(ctx, dev, 22, 1); // CULLMODE NONE
    IDirect3DDevice9::SetFVF(ctx, dev, 0x44);
    check_replica(ctx, "state");
    assert_eq!(IDirect3DDevice9::BeginScene(ctx, dev), S_OK);
    assert_eq!(
        IDirect3DDevice9::Clear(ctx, dev, 0, 0, 1, RED, 1.0, 0),
        S_OK
    );
    let up = quad(0.0, 0.0, 32.0, 64.0, GREEN);
    assert!(crate::guest::write_bytes(&mut ctx.memory, VERTS, &up));
    assert_eq!(
        IDirect3DDevice9::DrawPrimitiveUP(ctx, dev, 4, 2, VERTS, 20),
        S_OK
    );
    // The UP vertices are the program's to reuse once the call returns.
    assert!(crate::guest::write_bytes(
        &mut ctx.memory,
        VERTS,
        &quad(0.0, 0.0, 32.0, 64.0, YELLOW)
    ));
    check_replica(ctx, "DrawPrimitiveUP");
    // D3DUSAGE_DYNAMIC | WRITEONLY, D3DPOOL_DEFAULT.
    assert_eq!(
        IDirect3DDevice9::CreateVertexBuffer(ctx, dev, 120, 0x208, 0x44, 0, OUT, 0),
        S_OK
    );
    let vb = ctx.memory.read::<u32>(OUT);
    let fill = |ctx: &mut Context, c: u32| {
        assert_eq!(
            IDirect3DVertexBuffer9::Lock(ctx, vb, 0, 0, OUT, 0x2000),
            S_OK
        );
        let p = ctx.memory.read::<u32>(OUT);
        let q = quad(32.0, 0.0, 64.0, 32.0, c);
        let (a, b) = q.split_at(60);
        assert!(crate::guest::write_bytes(&mut ctx.memory, p, a));
        // A command while the buffer is locked (a red pixel cleared red): its delta must not
        // send the half-written buffer.
        ctx.memory.write(RECT, [63i32, 63, 64, 64]);
        assert_eq!(
            IDirect3DDevice9::Clear(ctx, dev, 1, RECT, 1, RED, 1.0, 0),
            S_OK
        );
        assert!(crate::guest::write_bytes(&mut ctx.memory, p + 60, b));
        assert_eq!(IDirect3DVertexBuffer9::Unlock(ctx, vb), S_OK);
    };
    fill(ctx, BLUE);
    assert_eq!(
        IDirect3DDevice9::SetStreamSource(ctx, dev, 0, vb, 0, 20),
        S_OK
    );
    assert_eq!(IDirect3DDevice9::DrawPrimitive(ctx, dev, 4, 0, 2), S_OK);
    fill(ctx, YELLOW);
    check_replica(ctx, "DrawPrimitive");
    assert_eq!(IDirect3DDevice9::EndScene(ctx, dev), S_OK);
    assert_eq!(
        IDirect3DDevice9::GetBackBuffer(ctx, dev, 0, 0, 0, OUT),
        S_OK
    );
    let bb = ctx.memory.read::<u32>(OUT);
    assert_eq!(IDirect3DSurface9::LockRect(ctx, bb, LR, 0, 0x10), S_OK);
    let (pitch, bits) = (ctx.memory.read::<u32>(LR), ctx.memory.read::<u32>(LR + 4));
    let px: Vec<u32> = (0..64u32)
        .flat_map(|y| (0..64u32).map(move |x| (x, y)))
        .map(|(x, y)| ctx.memory.read::<u32>(bits + y * pitch + 4 * x) | 0xff00_0000)
        .collect();
    assert_eq!(IDirect3DSurface9::UnlockRect(ctx, bb), S_OK);
    check_replica(ctx, "read back");
    px
}

fn hash(px: &[u32]) -> u64 {
    px.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, &p| {
        (h ^ p as u64).wrapping_mul(0x100_0000_01b3)
    })
}

fn scene_checked(cs_flag: &str) {
    let px = scene(cs_flag);
    let at = |x: usize, y: usize| px[y * 64 + x];
    assert_eq!(at(8, 32), GREEN, "the DrawPrimitiveUP half");
    assert_eq!(
        at(48, 8),
        BLUE,
        "the vertex buffer quad (drawn before its rewrite)"
    );
    assert_eq!(at(48, 48), RED, "the Clear");
    println!("PIXHASH {:016x}", hash(&px));
}

const OFF: &str = concat!(module_path!(), "::replica_scene_flag_off");
const ON: &str = concat!(module_path!(), "::replica_scene_flag_on_matches_off");

#[test]
fn replica_scene_flag_off() {
    in_own_process(OFF, || scene_checked("0"));
}

/// With the flag on: the replica equals the game's State after each step, the pixels are
/// right, and the image is the flag-off one exactly.
#[test]
fn replica_scene_flag_on_matches_off() {
    let on = in_own_process_output(ON, || scene_checked("1"));
    if on.is_empty() {
        return; // (the child)
    }
    let off = in_own_process_output(OFF, || scene_checked("0"));
    let pixhash = |out: &str| {
        // (After libtest's "test ... " on the same line.)
        out.split("PIXHASH ")
            .nth(1)
            .and_then(|r| r.split_whitespace().next())
            .map(str::to_string)
    };
    assert!(pixhash(&on).is_some(), "flag on printed no image:\n{on}");
    assert_eq!(pixhash(&on), pixhash(&off), "flag on and off images differ");
}

/// Hold the render thread until the returned sender fires (or 2 s pass, so a Present that
/// wrongly waits for it fails the test's checks instead of hanging it).
fn hold_render_thread() -> std::sync::mpsc::Sender<()> {
    let (tx, rx) = std::sync::mpsc::channel::<()>();
    cs::post(move || {
        let _ = rx.recv_timeout(std::time::Duration::from_secs(2));
    });
    tx
}

/// Let the held render thread go after 300 ms, setting RELEASED just before.
fn release_later(release: std::sync::mpsc::Sender<()>) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(300));
        RELEASED.store(true, std::sync::atomic::Ordering::SeqCst);
        let _ = release.send(());
    })
}

/// Whether release_later let the thread go (and clear it for the next one).
fn released() -> bool {
    RELEASED.swap(false, std::sync::atomic::Ordering::SeqCst)
}

static RELEASED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn presents_run() -> u64 {
    cs::PRESENTS_RUN.load(std::sync::atomic::Ordering::SeqCst)
}

/// Clear red, the left half green, EndScene.
fn frame(ctx: &mut Context, dev: u32) {
    IDirect3DDevice9::SetRenderState(ctx, dev, 7, 0); // ZENABLE
    IDirect3DDevice9::SetRenderState(ctx, dev, 137, 0); // LIGHTING
    IDirect3DDevice9::SetRenderState(ctx, dev, 22, 1); // CULLMODE NONE
    IDirect3DDevice9::SetFVF(ctx, dev, 0x44);
    assert_eq!(IDirect3DDevice9::BeginScene(ctx, dev), S_OK);
    assert_eq!(
        IDirect3DDevice9::Clear(ctx, dev, 0, 0, 1, RED, 1.0, 0),
        S_OK
    );
    let up = quad(0.0, 0.0, 32.0, 64.0, GREEN);
    assert!(crate::guest::write_bytes(&mut ctx.memory, VERTS, &up));
    assert_eq!(
        IDirect3DDevice9::DrawPrimitiveUP(ctx, dev, 4, 2, VERTS, 20),
        S_OK
    );
    assert_eq!(IDirect3DDevice9::EndScene(ctx, dev), S_OK);
}

/// Headless (no frame pixels wanted), so with the flag on Present is deferred: the game gets
/// S_OK while the render thread still holds the frame. A back-buffer LockRect after it (a sync
/// read-back) runs after the queued Present and sees the frame the program drew.
fn deferred_present_then_lock(cs_flag: &str) {
    // Safety: the test's own process, before anything reads the environment.
    unsafe {
        std::env::set_var("THESEUS_D3D9_CS", cs_flag);
        std::env::set_var("THESEUS_HEADLESS", "1");
    }
    let mut ctx = setup();
    let ctx = &mut ctx;
    let dev = device(ctx);
    assert_eq!(cs::on(), cs_flag == "1");
    frame(ctx, dev);
    let release = cs::on().then(hold_render_thread);
    assert_eq!(IDirect3DDevice9::Present(ctx, dev, 0, 0, 0, 0), S_OK);
    if let Some(release) = release {
        assert_eq!(
            presents_run(),
            0,
            "Present waited for the render thread (not deferred)"
        );
        let _ = release.send(());
    }
    assert_eq!(
        IDirect3DDevice9::GetBackBuffer(ctx, dev, 0, 0, 0, OUT),
        S_OK
    );
    let bb = ctx.memory.read::<u32>(OUT);
    assert_eq!(IDirect3DSurface9::LockRect(ctx, bb, LR, 0, 0x10), S_OK);
    if cs::on() {
        assert_eq!(
            presents_run(),
            1,
            "LockRect returned before the Present ran"
        );
    }
    let (pitch, bits) = (ctx.memory.read::<u32>(LR), ctx.memory.read::<u32>(LR + 4));
    let at = |x: u32, y: u32| ctx.memory.read::<u32>(bits + y * pitch + 4 * x) | 0xff00_0000;
    assert_eq!(at(8, 32), GREEN, "the frame's DrawPrimitiveUP");
    assert_eq!(at(48, 32), RED, "the frame's Clear");
    assert_eq!(IDirect3DSurface9::UnlockRect(ctx, bb), S_OK);
    check_replica(ctx, "read back after Present");
}

#[test]
fn deferred_present_then_lockrect_flag_off() {
    in_own_process(
        concat!(module_path!(), "::deferred_present_then_lockrect_flag_off"),
        || deferred_present_then_lock("0"),
    );
}

#[test]
fn deferred_present_then_lockrect_sees_frame() {
    in_own_process(
        concat!(
            module_path!(),
            "::deferred_present_then_lockrect_sees_frame"
        ),
        || deferred_present_then_lock("1"),
    );
}

/// THESEUS_D3D9_TIMING (timing.rs) times a draw where its work runs: with the flag on, `draw`
/// is the render thread's and the game thread's share is `enqueue`; off, `draw` is the game
/// thread's and nothing is `enqueue`.
fn timed_where_the_work_runs(cs_flag: &str) {
    // Safety: the test's own process, before anything reads the environment.
    unsafe {
        std::env::set_var("THESEUS_D3D9_CS", cs_flag);
        std::env::set_var("THESEUS_HEADLESS", "1");
        std::env::set_var("THESEUS_D3D9_TIMING", "1");
    }
    let mut ctx = setup();
    let ctx = &mut ctx;
    let dev = device(ctx);
    assert_eq!(cs::on(), cs_flag == "1");
    assert!(super::timing::on());
    // Two frames: the first Present starts the report period (timing::frame_done restarts the
    // totals), the second's are counted. After each, a back-buffer LockRect reads back in sync:
    // every job queued before it has run.
    for _ in 0..2 {
        frame(ctx, dev);
        assert_eq!(IDirect3DDevice9::Present(ctx, dev, 0, 0, 0, 0), S_OK);
        assert_eq!(
            IDirect3DDevice9::GetBackBuffer(ctx, dev, 0, 0, 0, OUT),
            S_OK
        );
        let bb = ctx.memory.read::<u32>(OUT);
        assert_eq!(IDirect3DSurface9::LockRect(ctx, bb, LR, 0, 0x10), S_OK);
        assert_eq!(IDirect3DSurface9::UnlockRect(ctx, bb), S_OK);
    }
    use super::timing::{Phase, calls_for_tests as calls};
    let (game, render) = (calls(false, Phase::Draw), calls(true, Phase::Draw));
    let enqueued = calls(false, Phase::Enqueue);
    if cs::on() {
        assert!(render >= 1, "no draw timed on the render thread");
        assert_eq!(game, 0, "a draw's enqueue timed as draw");
        assert!(enqueued >= 1, "the game thread's hand-off untimed");
        assert!(
            calls(true, Phase::Present) >= 1,
            "present not timed where it ran"
        );
    } else {
        assert!(game >= 1, "no draw timed");
        assert_eq!((render, enqueued), (0, 0));
    }
}

#[test]
fn timing_draw_flag_off() {
    in_own_process(concat!(module_path!(), "::timing_draw_flag_off"), || {
        timed_where_the_work_runs("0")
    });
}

#[test]
fn timing_draw_is_the_render_threads_work() {
    in_own_process(
        concat!(module_path!(), "::timing_draw_is_the_render_threads_work"),
        || timed_where_the_work_runs("1"),
    );
}

/// With Present deferred, the sync entry points drain first: a sync call made while a Present
/// is still queued (render thread held) observes it finished; and with THESEUS_D3D9_CS_FRAMES=1
/// the next Present waits until the earlier one ran (the frame gate).
#[test]
fn sync_calls_drain_deferred_present() {
    in_own_process(
        concat!(module_path!(), "::sync_calls_drain_deferred_present"),
        || {
            // Safety: the test's own process, before anything reads the environment.
            unsafe {
                std::env::set_var("THESEUS_D3D9_CS", "1");
                std::env::set_var("THESEUS_HEADLESS", "1");
                std::env::set_var("THESEUS_D3D9_CS_FRAMES", "1");
            }
            let mut ctx = setup();
            let ctx = &mut ctx;
            let dev = device(ctx);
            assert!(cs::on());
            frame(ctx, dev);
            let release = hold_render_thread();
            assert_eq!(IDirect3DDevice9::Present(ctx, dev, 0, 0, 0, 0), S_OK);
            assert_eq!(presents_run(), 0, "Present was not deferred");
            // The sync path the read-back / getter entry points take (cs::call): it runs, and
            // sees the queued Present done, only after the render thread is let go.
            let r = release_later(release);
            let seen = {
                let mut st = lock();
                cs::call(ctx, &mut st, |_, _| presents_run())
            };
            assert!(
                released(),
                "cs::call returned before the render thread was let go"
            );
            r.join().unwrap();
            assert_eq!(seen, 1, "a sync call ran before the deferred Present");
            // The phase-1a path (cs::sync: init, recreate, the backend cache): the same.
            frame(ctx, dev);
            let release = hold_render_thread();
            assert_eq!(IDirect3DDevice9::Present(ctx, dev, 0, 0, 0, 0), S_OK);
            assert_eq!(presents_run(), 1, "the second Present was not deferred");
            let r = release_later(release);
            assert_eq!(
                cs::sync(presents_run),
                2,
                "cs::sync ran before the deferred Present"
            );
            assert!(
                released(),
                "cs::sync returned before the render thread was let go"
            );
            r.join().unwrap();
            // The frame gate (THESEUS_D3D9_CS_FRAMES=1): one Present may be queued; the next
            // waits until it ran.
            frame(ctx, dev);
            let release = hold_render_thread();
            assert_eq!(IDirect3DDevice9::Present(ctx, dev, 0, 0, 0, 0), S_OK);
            frame(ctx, dev);
            assert_eq!(presents_run(), 2, "a Present ran while the thread was held");
            let r = release_later(release);
            assert_eq!(IDirect3DDevice9::Present(ctx, dev, 0, 0, 0, 0), S_OK);
            assert!(
                released(),
                "the Present after a queued one returned before the render thread ran"
            );
            r.join().unwrap();
            assert!(presents_run() >= 3, "the queued Present had not run");
        },
    );
}

/// A D3DPOOL_SYSTEMMEM vertex buffer (the per-draw upload path, setup_vertices) holding `b`.
fn sysmem_vb(ctx: &mut Context, dev: u32, b: &[u8]) -> u32 {
    assert_eq!(
        IDirect3DDevice9::CreateVertexBuffer(ctx, dev, b.len() as u32, 0, 0, 2, OUT, 0),
        S_OK
    );
    let vb = ctx.memory.read::<u32>(OUT);
    assert_eq!(IDirect3DVertexBuffer9::Lock(ctx, vb, 0, 0, OUT, 0), S_OK);
    let p = ctx.memory.read::<u32>(OUT);
    assert!(crate::guest::write_bytes(&mut ctx.memory, p, b));
    assert_eq!(IDirect3DVertexBuffer9::Unlock(ctx, vb), S_OK);
    vb
}

/// Two streams read by one draw (issue 2386): stream 0 the positions, stream 1 the colours.
/// Draw 1: both streams in one stride-24 buffer, stream 1 at offset 16, so its range (offset +
/// 6 vertices x 24) runs 16 bytes past the buffer while every colour the draw reads is in it
/// (wined3d loads the whole buffer and draws, dlls/wined3d/context.c
/// wined3d_stream_info_from_declaration; nothing checks the range). Draw 2: stream 1 has
/// stride 0, one colour for every vertex (wined3d: a constant attribute,
/// dlls/wined3d/context_gl.c wined3d_context_gl_load_numbered_arrays). Returns the pixels.
fn streams_scene(cs_flag: &str) -> Vec<u32> {
    // Safety: the test's own process, before anything reads the environment.
    unsafe { std::env::set_var("THESEUS_D3D9_CS", cs_flag) };
    let mut ctx = setup();
    let ctx = &mut ctx;
    let dev = device(ctx);
    assert_eq!(cs::on(), cs_flag == "1");
    IDirect3DDevice9::SetRenderState(ctx, dev, 7, 0); // ZENABLE
    IDirect3DDevice9::SetRenderState(ctx, dev, 137, 0); // LIGHTING
    IDirect3DDevice9::SetRenderState(ctx, dev, 22, 1); // CULLMODE NONE
    // D3DVERTEXELEMENT9 {Stream, Offset, Type, Method, Usage, UsageIndex}: FLOAT4 POSITIONT
    // from stream 0, D3DCOLOR COLOR0 from stream 1, D3DDECL_END.
    let mut decl = Vec::new();
    for (stream, ty, usage) in [(0u16, 3u8, 9u8), (1, 4, 10), (0xff, 17, 0)] {
        decl.extend_from_slice(&stream.to_le_bytes());
        decl.extend_from_slice(&0u16.to_le_bytes());
        decl.extend_from_slice(&[ty, 0, usage, 0]);
    }
    assert!(crate::guest::write_bytes(&mut ctx.memory, VERTS, &decl));
    assert_eq!(
        IDirect3DDevice9::CreateVertexDeclaration(ctx, dev, VERTS, OUT),
        S_OK
    );
    let vdecl = ctx.memory.read::<u32>(OUT);
    assert_eq!(
        IDirect3DDevice9::SetVertexDeclaration(ctx, dev, vdecl),
        S_OK
    );
    // quad()'s 20-byte vertices padded to 24.
    let pad24 = |q: Vec<u8>| -> Vec<u8> {
        q.chunks(20)
            .flat_map(|v| v.iter().copied().chain([0u8; 4]))
            .collect()
    };
    let shared = sysmem_vb(ctx, dev, &pad24(quad(32.0, 0.0, 64.0, 32.0, BLUE)));
    let positions = sysmem_vb(ctx, dev, &pad24(quad(0.0, 32.0, 32.0, 64.0, RED)));
    let colour = sysmem_vb(ctx, dev, &GREEN.to_le_bytes());
    assert_eq!(IDirect3DDevice9::BeginScene(ctx, dev), S_OK);
    assert_eq!(
        IDirect3DDevice9::Clear(ctx, dev, 0, 0, 1, RED, 1.0, 0),
        S_OK
    );
    for (s0, (s1, off1, stride1)) in [(shared, (shared, 16, 24)), (positions, (colour, 0, 0))] {
        assert_eq!(
            IDirect3DDevice9::SetStreamSource(ctx, dev, 0, s0, 0, 24),
            S_OK
        );
        assert_eq!(
            IDirect3DDevice9::SetStreamSource(ctx, dev, 1, s1, off1, stride1),
            S_OK
        );
        assert_eq!(IDirect3DDevice9::DrawPrimitive(ctx, dev, 4, 0, 2), S_OK);
        check_replica(ctx, "DrawPrimitive");
    }
    assert_eq!(IDirect3DDevice9::EndScene(ctx, dev), S_OK);
    assert_eq!(
        IDirect3DDevice9::GetBackBuffer(ctx, dev, 0, 0, 0, OUT),
        S_OK
    );
    let bb = ctx.memory.read::<u32>(OUT);
    assert_eq!(IDirect3DSurface9::LockRect(ctx, bb, LR, 0, 0x10), S_OK);
    let (pitch, bits) = (ctx.memory.read::<u32>(LR), ctx.memory.read::<u32>(LR + 4));
    let px: Vec<u32> = (0..64u32)
        .flat_map(|y| (0..64u32).map(move |x| (x, y)))
        .map(|(x, y)| ctx.memory.read::<u32>(bits + y * pitch + 4 * x) | 0xff00_0000)
        .collect();
    assert_eq!(IDirect3DSurface9::UnlockRect(ctx, bb), S_OK);
    px
}

fn streams_scene_checked(cs_flag: &str) {
    let px = streams_scene(cs_flag);
    let at = |x: usize, y: usize| px[y * 64 + x];
    assert_eq!(
        at(48, 8),
        BLUE,
        "the shared buffer's draw (stream 1 at offset 16)"
    );
    assert_eq!(at(16, 48), GREEN, "the stride-0 colour, every vertex");
    assert_eq!(at(48, 48), RED, "the Clear");
    println!("PIXHASH {:016x}", hash(&px));
}

const STREAMS_OFF: &str = concat!(module_path!(), "::streams_past_the_buffer_flag_off");
const STREAMS_ON: &str = concat!(
    module_path!(),
    "::streams_past_the_buffer_flag_on_matches_off"
);

#[test]
fn streams_past_the_buffer_flag_off() {
    in_own_process(STREAMS_OFF, || streams_scene_checked("0"));
}

/// Issue 2386: with the flag on, neither draw is skipped and the image is the flag-off one.
#[test]
fn streams_past_the_buffer_flag_on_matches_off() {
    let on = in_own_process_output(STREAMS_ON, || streams_scene_checked("1"));
    if on.is_empty() {
        return; // (the child)
    }
    let off = in_own_process_output(STREAMS_OFF, || streams_scene_checked("0"));
    let pixhash = |out: &str| {
        out.split("PIXHASH ")
            .nth(1)
            .and_then(|r| r.split_whitespace().next())
            .map(str::to_string)
    };
    assert!(pixhash(&on).is_some(), "flag on printed no image:\n{on}");
    assert_eq!(pixhash(&on), pixhash(&off), "flag on and off images differ");
}
