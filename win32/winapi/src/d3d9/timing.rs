//! THESEUS_D3D9_TIMING=1 (native only): the wall time the rendering backend spends in each phase
//! of its work, logged every 600 frames as milliseconds per frame (with calls per frame), beside
//! the frame's own wall time. It answers "where does a present's time go on this GPU": a phase
//! that costs more on one driver than another (a synchronous readback, a buffer update that
//! waits for the GPU, a shader compile) shows up as that phase's share growing (Crysis: the
//! RTX 4090 cost more per present than the integrated Intel GPU).
//!
//! The phases nest: `draw` includes its sub-phases (`draw.targets` ... `draw.rest`). Off, a span
//! costs one load of a flag; on, two clock reads and two atomic adds.
//!
//! With the render thread (THESEUS_D3D9_CS=1, cs.rs), the GL backend's work phases are timed
//! inside its jobs (backend.rs), so they time the work on the thread that does it; the game
//! thread's hand-off of those calls (the state diff, the queueing, a sync call's wait) is
//! `enqueue`. The report keeps the threads apart: the game thread's phases, then "render
//! thread:" and its own, each per presented frame.
// provenance: clean

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// A phase of the backend's work.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// Backend::draw, all of it.
    Draw,
    /// Its render target and depth binding (framebuffer objects).
    DrawTargets,
    /// Its fixed state (viewport, blend, depth, raster).
    DrawState,
    /// Finding or building its GL program (a miss compiles and links).
    DrawProgram,
    /// Its uniforms (shader constants, fixed-function state).
    DrawUniforms,
    /// Its textures and samplers (uploads of changed levels included).
    DrawTextures,
    /// The rest: vertex and index buffers (uploads of locked ranges), attributes, the draw call.
    DrawRest,
    Clear,
    ColorFill,
    StretchRect,
    GenMips,
    /// Surface readbacks for the program (read_rgba, read_back, read_depth).
    ReadBack,
    /// Present: the blit to the frame and its readback (natively, a frame late).
    Present,
    /// Showing a presented frame (handing its pixels to the window).
    Show,
    /// The render thread on: the game thread's time in an entry point whose work went there
    /// (the replica diff and queueing; for a sync call, its wait too).
    Enqueue,
    /// Every other backend entry point.
    Other,
}

const PHASES: [Phase; 16] = [
    Phase::Draw,
    Phase::DrawTargets,
    Phase::DrawState,
    Phase::DrawProgram,
    Phase::DrawUniforms,
    Phase::DrawTextures,
    Phase::DrawRest,
    Phase::Clear,
    Phase::ColorFill,
    Phase::StretchRect,
    Phase::GenMips,
    Phase::ReadBack,
    Phase::Present,
    Phase::Show,
    Phase::Enqueue,
    Phase::Other,
];

impl Phase {
    pub fn name(self) -> &'static str {
        match self {
            Phase::Draw => "draw",
            Phase::DrawTargets => "draw.targets",
            Phase::DrawState => "draw.state",
            Phase::DrawProgram => "draw.program",
            Phase::DrawUniforms => "draw.uniforms",
            Phase::DrawTextures => "draw.textures",
            Phase::DrawRest => "draw.rest",
            Phase::Clear => "clear",
            Phase::ColorFill => "color_fill",
            Phase::StretchRect => "stretch_rect",
            Phase::GenMips => "gen_mips",
            Phase::ReadBack => "read_back",
            Phase::Present => "present",
            Phase::Show => "show",
            Phase::Enqueue => "enqueue",
            Phase::Other => "other",
        }
    }

    /// The phase of a backend entry point (gfx.rs dispatch!, by its name).
    pub fn of_entry(name: &str) -> Phase {
        match name {
            "draw" => Phase::Draw,
            "clear" => Phase::Clear,
            "color_fill" => Phase::ColorFill,
            "stretch_rect" => Phase::StretchRect,
            "gen_mips" => Phase::GenMips,
            "read_rgba" | "read_back" | "read_depth" => Phase::ReadBack,
            "present" => Phase::Present,
            "show" => Phase::Show,
            _ => Phase::Other,
        }
    }

    /// Whether the GL backend times this entry point's work inside its job (backend.rs: the
    /// render thread's when the flag is on, else right here), leaving the dispatch only the
    /// hand-off.
    fn timed_in_job(name: &str) -> bool {
        matches!(
            name,
            "draw"
                | "clear"
                | "color_fill"
                | "stretch_rect"
                | "gen_mips"
                | "read_rgba"
                | "read_back"
                | "present"
        )
    }

    fn index(self) -> usize {
        PHASES
            .iter()
            .position(|&p| p == self)
            .unwrap_or(PHASES.len())
    }
}

/// Per phase: nanoseconds and calls since the last report, the game thread's (and any other
/// calling thread's) and the render thread's apart.
struct Totals {
    nanos: [AtomicU64; PHASES.len()],
    calls: [AtomicU64; PHASES.len()],
}

static TOTALS: [Totals; 2] = [const {
    Totals {
        nanos: [const { AtomicU64::new(0) }; PHASES.len()],
        calls: [const { AtomicU64::new(0) }; PHASES.len()],
    }
}; 2];

/// The totals' index of the calling thread: 1 on the render thread, else 0.
fn thread_slot() -> usize {
    usize::from(super::cs::on_render_thread())
}

/// Whether THESEUS_D3D9_TIMING is set (read once; never in the browser, whose clock is the
/// page's).
pub fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        cfg!(not(target_family = "wasm")) && host::env_var("THESEUS_D3D9_TIMING").is_some()
    })
}

/// A phase being timed: its time is added when the span is dropped.
pub struct Span {
    phase: Phase,
    start: std::time::Instant,
}

impl Drop for Span {
    fn drop(&mut self) {
        let nanos = u64::try_from(self.start.elapsed().as_nanos()).unwrap_or(u64::MAX);
        add(thread_slot(), self.phase, nanos);
    }
}

fn add(slot: usize, phase: Phase, nanos: u64) {
    let i = phase.index();
    let Some(t) = TOTALS.get(slot) else {
        return;
    };
    if let (Some(n), Some(c)) = (t.nanos.get(i), t.calls.get(i)) {
        n.fetch_add(nanos, Relaxed);
        c.fetch_add(1, Relaxed);
    }
}

/// Time `phase` until the returned span is dropped (None, costing nothing more, when off).
pub fn span(phase: Phase) -> Option<Span> {
    on().then(|| Span {
        phase,
        start: std::time::Instant::now(),
    })
}

/// The span of backend entry point `name` (gfx.rs dispatch!, timing on). An entry whose GL work
/// is timed inside its job gets none here, or `enqueue` while that job is queued for the render
/// thread; WebGPU's and the other entries time the call itself.
pub fn entry_span(name: &str, webgpu: bool) -> Option<Span> {
    if !webgpu && Phase::timed_in_job(name) {
        return if super::cs::deferring() {
            span(Phase::Enqueue)
        } else {
            None
        };
    }
    span(Phase::of_entry(name))
}

/// The report of `frames` frames that took `wall` nanoseconds, taking the totals (they restart
/// at 0): "wall W ms/frame; <phase> T ms C calls/frame; ..." for each phase that ran on the
/// game thread, then, if the render thread ran any, "; render thread: <phase> ...; ..." (its
/// times per presented frame too, so the two threads' work are never summed).
fn take_report(frames: u64, wall: u64) -> String {
    let frames = frames.max(1) as f64;
    let mut out = format!("wall {:.2} ms/frame", wall as f64 / 1e6 / frames);
    for (slot, t) in TOTALS.iter().enumerate() {
        let mut first = true;
        for (i, phase) in PHASES.iter().enumerate() {
            let (Some(n), Some(c)) = (t.nanos.get(i), t.calls.get(i)) else {
                continue;
            };
            let (nanos, calls) = (n.swap(0, Relaxed), c.swap(0, Relaxed));
            if calls == 0 {
                continue;
            }
            let thread = if slot == 1 && first {
                "render thread: "
            } else {
                ""
            };
            first = false;
            out.push_str(&format!(
                "; {thread}{} {:.3} ms {:.1} calls/frame",
                phase.name(),
                nanos as f64 / 1e6 / frames,
                calls as f64 / frames
            ));
        }
    }
    out
}

/// Frame `frames` was presented (mod.rs frame_done): every 600th logs the phases' times since
/// the last report.
pub fn frame_done(frames: u64) {
    if !on() {
        return;
    }
    static LAST: std::sync::Mutex<Option<(u64, std::time::Instant)>> = std::sync::Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    let now = std::time::Instant::now();
    let Some((from, at)) = *last else {
        *last = Some((frames, now));
        take_report(1, 0);
        return;
    };
    if frames < from.saturating_add(600) {
        return;
    }
    let wall = u64::try_from(now.duration_since(at).as_nanos()).unwrap_or(u64::MAX);
    let report = take_report(frames.saturating_sub(from), wall);
    *last = Some((frames, now));
    log::info!("d3d9 timing: frames {from}-{frames}: {report}");
}

/// Calls of `phase` counted since the last report, the render thread's (`render`) or the
/// others'.
#[cfg(test)]
pub(super) fn calls_for_tests(render: bool, phase: Phase) -> u64 {
    TOTALS
        .get(usize::from(render))
        .and_then(|t| t.calls.get(phase.index()))
        .map_or(0, |c| c.load(Relaxed))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_phase_has_its_own_slot_and_name() {
        let mut names: Vec<_> = PHASES.iter().map(|p| p.name()).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), PHASES.len());
        for (i, p) in PHASES.iter().enumerate() {
            assert_eq!(p.index(), i);
        }
    }

    #[test]
    fn entry_points_map_to_their_phases() {
        assert_eq!(Phase::of_entry("draw"), Phase::Draw);
        assert_eq!(Phase::of_entry("present"), Phase::Present);
        assert_eq!(Phase::of_entry("read_rgba"), Phase::ReadBack);
        assert_eq!(Phase::of_entry("read_back"), Phase::ReadBack);
        assert_eq!(Phase::of_entry("forget"), Phase::Other);
    }

    #[test]
    fn gl_work_entries_leave_the_dispatch_only_the_hand_off() {
        // Timing off in tests: no span either way; what matters is which entries the GL
        // backend times inside its jobs (backend.rs), and that WebGPU's never are.
        for name in ["draw", "clear", "present", "read_back", "read_rgba"] {
            assert!(Phase::timed_in_job(name), "{name}");
        }
        for name in ["show", "forget", "init", "dump_surface"] {
            assert!(!Phase::timed_in_job(name), "{name}");
        }
        assert_eq!(Phase::Enqueue.name(), "enqueue");
    }

    #[test]
    fn a_report_gives_per_frame_times_and_restarts_the_totals() {
        // The only test that adds to the totals (they are process-wide).
        add(0, Phase::GenMips, 3_000_000);
        add(0, Phase::GenMips, 3_000_000);
        add(0, Phase::Show, 1_500_000);
        add(1, Phase::Draw, 8_000_000);
        let report = take_report(2, 40_000_000);
        assert!(report.starts_with("wall 20.00 ms/frame"), "{report}");
        assert!(
            report.contains("gen_mips 3.000 ms 1.0 calls/frame"),
            "{report}"
        );
        assert!(report.contains("show 0.750 ms 0.5 calls/frame"), "{report}");
        // The render thread's after the game thread's, never summed with them.
        assert!(
            report.ends_with("; render thread: draw 4.000 ms 0.5 calls/frame"),
            "{report}"
        );
        assert_eq!(report.matches("draw").count(), 1, "{report}");
        let again = take_report(1, 0);
        assert!(!again.contains("gen_mips"), "{again}");
        assert!(!again.contains("render thread"), "{again}");
    }
}
