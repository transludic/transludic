//! THESEUS_D3D9_TIMING=1 (native only): the wall time the rendering backend spends in each phase
//! of its work, logged every 600 frames as milliseconds per frame (with calls per frame), beside
//! the frame's own wall time. It answers "where does a present's time go on this GPU": a phase
//! that costs more on one driver than another (a synchronous readback, a buffer update that
//! waits for the GPU, a shader compile) shows up as that phase's share growing (Crysis: the
//! RTX 4090 cost more per present than the integrated Intel GPU).
//!
//! The phases nest: `draw` includes its sub-phases (`draw.targets` ... `draw.rest`). Off, a span
//! costs one load of a flag; on, two clock reads and two atomic adds.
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
    /// Every other backend entry point.
    Other,
}

const PHASES: [Phase; 15] = [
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

    fn index(self) -> usize {
        PHASES
            .iter()
            .position(|&p| p == self)
            .unwrap_or(PHASES.len())
    }
}

/// Per phase: nanoseconds and calls since the last report.
struct Totals {
    nanos: [AtomicU64; PHASES.len()],
    calls: [AtomicU64; PHASES.len()],
}

static TOTALS: Totals = Totals {
    nanos: [const { AtomicU64::new(0) }; PHASES.len()],
    calls: [const { AtomicU64::new(0) }; PHASES.len()],
};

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
        add(self.phase, nanos);
    }
}

fn add(phase: Phase, nanos: u64) {
    let i = phase.index();
    if let (Some(n), Some(c)) = (TOTALS.nanos.get(i), TOTALS.calls.get(i)) {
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

/// The report of `frames` frames that took `wall` nanoseconds, taking the totals (they restart
/// at 0): "wall W ms/frame; <phase> T ms C calls/frame; ..." for each phase that ran.
fn take_report(frames: u64, wall: u64) -> String {
    let frames = frames.max(1) as f64;
    let mut out = format!("wall {:.2} ms/frame", wall as f64 / 1e6 / frames);
    for (i, phase) in PHASES.iter().enumerate() {
        let (Some(n), Some(c)) = (TOTALS.nanos.get(i), TOTALS.calls.get(i)) else {
            continue;
        };
        let (nanos, calls) = (n.swap(0, Relaxed), c.swap(0, Relaxed));
        if calls == 0 {
            continue;
        }
        out.push_str(&format!(
            "; {} {:.3} ms {:.1} calls/frame",
            phase.name(),
            nanos as f64 / 1e6 / frames,
            calls as f64 / frames
        ));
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
    fn a_report_gives_per_frame_times_and_restarts_the_totals() {
        // The only test that adds to the totals (they are process-wide).
        add(Phase::GenMips, 3_000_000);
        add(Phase::GenMips, 3_000_000);
        add(Phase::Show, 1_500_000);
        let report = take_report(2, 40_000_000);
        assert!(report.starts_with("wall 20.00 ms/frame"), "{report}");
        assert!(
            report.contains("gen_mips 3.000 ms 1.0 calls/frame"),
            "{report}"
        );
        assert!(report.contains("show 0.750 ms 0.5 calls/frame"), "{report}");
        assert!(!report.contains("draw"), "{report}");
        let again = take_report(1, 0);
        assert!(!again.contains("gen_mips"), "{again}");
    }
}
