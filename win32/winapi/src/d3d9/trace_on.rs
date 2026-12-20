//! THESEUS_D3D9_TRACE_ON=<path substring>[:<frames>]: start the device trace (as
//! THESEUS_D3D9_TRACE does) when the program opens a file whose path contains the substring
//! (case-insensitive, `\` and `/` alike), for the rest of that frame and the `frames` after it
//! (8 when not given). For an event whose frame moves between runs but that opens a file of its
//! own, e.g. Crysis's death view (issue 2170: `death_00`, frame ~5488 in one run, ~300 frames
//! off in the next): pair it with THESEUS_D3D9_RTDUMP=<dir> (+ THESEUS_D3D9_RTDUMP_ALL=1) for
//! the targets of those frames. kernel32's create_file, under CreateFileA/W, CreateFile2,
//! OpenFile/_lopen and the overlapped opens, calls `opened` (one line); the frame count comes
//! from super::trace_frame.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

/// The frames traced after the opening one when the spec gives none.
const DEFAULT_FRAMES: u64 = 8;

/// The frame super::trace_frame saw last (frame n: the calls after the n-th Present).
static FRAME: AtomicU64 = AtomicU64::new(0);
/// One past the last frame to trace once armed; 0 while not armed.
static END: AtomicU64 = AtomicU64::new(0);

/// THESEUS_D3D9_TRACE_ON's (substring, frames), parsed once; None when unset or invalid.
fn spec() -> Option<&'static (String, u64)> {
    static SPEC: OnceLock<Option<(String, u64)>> = OnceLock::new();
    SPEC.get_or_init(|| {
        let raw = host::env_var("THESEUS_D3D9_TRACE_ON")?;
        let spec = parse_spec(&raw);
        if spec.is_none() {
            log::warn!("THESEUS_D3D9_TRACE_ON={raw:?}: not <path substring>[:<frames>]; ignored");
        }
        spec
    })
    .as_ref()
}

/// `<substring>[:<frames>]` as (normalised substring, frames). A tail after the last `:` that
/// isn't a number is part of the path (`C:\x`). None for an empty substring.
pub(super) fn parse_spec(raw: &str) -> Option<(String, u64)> {
    let (sub, frames) = raw
        .rsplit_once(':')
        .and_then(|(sub, n)| Some((sub, n.trim().parse::<u64>().ok()?)))
        .unwrap_or((raw, DEFAULT_FRAMES));
    let sub = normalise(sub.trim());
    (!sub.is_empty()).then_some((sub, frames))
}

/// A path as matched: lower case, `\` as `/`.
fn normalise(path: &str) -> String {
    path.to_lowercase().replace('\\', "/")
}

/// The end (one past the last traced frame) a file opened in `frame` arms, if its path matches.
pub(super) fn arm_end(spec: &(String, u64), path: &str, frame: u64) -> Option<u64> {
    normalise(path)
        .contains(spec.0.as_str())
        .then(|| frame.saturating_add(spec.1).saturating_add(1))
}

/// The program opened `path` (kernel32 create_file, whether or not the open succeeds): arm the
/// trace if it matches THESEUS_D3D9_TRACE_ON. A later match extends the window.
pub fn opened(path: &str) {
    let Some(spec) = spec() else {
        return;
    };
    let frame = FRAME.load(Ordering::Relaxed);
    let Some(end) = arm_end(spec, path, frame) else {
        return;
    };
    END.fetch_max(end, Ordering::Relaxed);
    // From this call on, not from the next Present: the frame that opened it is traced too.
    super::TRACE.store(true, Ordering::Relaxed);
    log::warn!(
        "THESEUS_D3D9_TRACE_ON: {path} opened in frame {frame}: tracing to frame {}",
        end.saturating_sub(1)
    );
}

/// From super::trace_frame, at each Present (`frame` begins): None when THESEUS_D3D9_TRACE_ON
/// is unset, else whether `frame` is in an armed window.
pub(super) fn at_frame(frame: u64) -> Option<bool> {
    spec()?;
    FRAME.store(frame, Ordering::Relaxed);
    Some(frame < END.load(Ordering::Relaxed))
}
