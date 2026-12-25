//! THESEUS_INPUT (see host::env_var): scripted input for headless runs, in the syntax tools/xinput.py
//! uses for the Wine baseline, e.g. "wait:20 move:320,240 click wait:2 key:Escape".
//! `wait:S` delays the steps after it by S seconds; the others run when reached. `click` and
//! `rclick` press and release the left or right button where the cursor is; `press`/`release`
//! and `rpress`/`rrelease` hold and let go of it (a click that spans frames). `key:K`
//! presses and releases K; `down:K` and `up:K` hold and release it; `look:DX,DY` is relative
//! mouse motion (as under a browser's pointer lock). `tap:X,Y` is a touch: MouseTo (X,Y),
//! homing, then a click at the cursor; `point:X,Y` the same without the click; `to:X,Y` a
//! MouseTo without homing; `wheel:N` turns the
//! wheel N notches. The events enter the same queue as real host input.
//!
//! Steps that wait for the game rather than the clock (robust on a loaded machine): `frames:N`
//! waits until N more frames have been presented; `until:X,Y,RRGGBB` until the presented
//! frame's pixel at (X,Y) has that color; `tapuntil:TX,TY,X,Y,RRGGBB` taps (TX,TY) every two
//! seconds until it does (a button that only takes clicks once the game is ready for them).
//! The frame steps need presented frames to go through user32's frame hook (dump_frame).
//! `view:DX,DY` scrolls a program's view (host::Message::ViewScroll); `snap` asks for a snapshot
//! of guest memory (THESEUS_SNAP_DIR, a debugging aid). `deactivate` and `activate` are the host
//! window losing and getting back the focus (another application taking the foreground, the
//! user switching back: host::Message::Deactivate and Activate); e.g. `deactivate wait:3
//! activate` (a paused game may present no frames meanwhile: wait on the clock, not frames).
//!
//! `clock:frames` (issue 2644) paces the steps after it on the game's time instead of the host's:
//! a route clock that moves only at presented frames, by the host time since the previous one but
//! at most a cap (`clock:frames,MS`; PACE_CAP_MS by default). A game with a variable time step
//! clamps its frame time the same way (Crysis: max_time_step, 0.25 s), so at a low frame rate the
//! steps keep their place in the game, and a stopped process (a frozen cgroup) adds one capped
//! frame instead of releasing every step that came due meanwhile. Each wait counts from when the
//! one before it was due, not from the poll that saw it, so a long route doesn't drift by a frame
//! per wait. A route clock stands still while nothing is presented (`deactivate wait:3` hangs):
//! `clock:wall` goes back to host time. Without either, routes run on host time as before. The
//! route clock ends with the steps (steps pushed later run on host time), and a `clock:` step that
//! doesn't parse refuses the whole script: a route meant for the route clock doesn't silently run
//! on host time (issue 2683).

use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use host::{KeyMessage, Message, MouseButton, MouseMessage};

enum Step {
    Wait(u32),
    Move(u32, u32),
    Click(MouseButton),
    /// Hold or release a mouse button on its own (so a click can span frames): button, down.
    MousePress(MouseButton, bool),
    /// vkey, scancode, extended; then whether to press, release, or both.
    Key(u8, u8, bool, Press),
    Look(i32, i32),
    /// MouseTo, with home; a tap also clicks.
    To(i32, i32, bool, bool),
    Wheel(i32),
    /// Wait for this many presented frames from when the step is reached (then the frame count
    /// to reach).
    Frames(u64, Option<u64>),
    /// Wait until the presented frame's pixel at (x, y) is this RGB; with a tap target, tap it
    /// every TAP_EVERY_MS meanwhile.
    Until {
        x: u32,
        y: u32,
        rgb: u32,
        tap: Option<(i32, i32)>,
        last_tap: Option<u32>,
    },
    /// Ask for a snapshot of guest memory (SNAP, taken where a hook has the context).
    Snap,
    /// Scroll the view (host::Message::ViewScroll).
    View(i32, i32),
    /// The host window loses (false) or gets back (true) the focus: host::Message::Deactivate
    /// or Activate (issue 1626).
    Focus(bool),
    /// Pace the steps after it on the route clock with this cap (ms), or on host time (0).
    Clock(u32),
}

/// The default cap (ms) on one frame's move of the route clock (`clock:frames`): at or under a
/// game's own clamp on its frame time (Crysis's max_time_step is 250 ms).
const PACE_CAP_MS: u32 = 100;
/// The route clock (`clock:frames`, issue 2644): its cap in ms (0: the script runs on host time),
/// its time in ms, and the host time of the last presented frame. Atomics, not SCRIPT: frames may
/// be presented on another thread than the one polling the script.
static PACE_CAP: AtomicU32 = AtomicU32::new(0);
static PACE_MS: AtomicU32 = AtomicU32::new(0);
static PACE_LAST: AtomicU32 = AtomicU32::new(NO_FRAME);
/// PACE_LAST before the route clock's first frame, which only starts it: the host time where the
/// `clock:` step ran may be another thread's, and on the web each worker's clock has its own origin.
const NO_FRAME: u32 = u32::MAX;

/// A frame was presented (window.rs dump_frame): with a route clock on, it moves by the host time
/// since the previous frame, at most the cap. Without one, it doesn't read the clock (on the web
/// that is a call out to JavaScript).
pub(crate) fn frame_presented() {
    // Acquire pairs with Step::Clock's Release: a cap seen here comes with its PACE_MS and
    // PACE_LAST (issue 2683).
    let cap = PACE_CAP.load(Ordering::Acquire);
    if cap == 0 {
        return;
    }
    #[cfg(test)]
    PRESENT_CLOCK_READS.fetch_add(1, Ordering::Relaxed);
    let now = host::host().time();
    let last = PACE_LAST.swap(now, Ordering::Relaxed);
    if last == NO_FRAME {
        return;
    }
    // Two threads presenting at once may swap in their times out of order: a step back is 0.
    let dt = now.wrapping_sub(last);
    let dt = if dt > i32::MAX as u32 { 0 } else { dt.min(cap) };
    PACE_MS.fetch_add(dt, Ordering::Relaxed);
}

/// Tests: host clock reads by frame_presented, which a route on host time must not make (on the
/// web each one is a call out to JavaScript).
#[cfg(test)]
pub(super) static PRESENT_CLOCK_READS: AtomicU32 = AtomicU32::new(0);

/// Tests: the last frame's host time, as a frame presented on another thread may leave it.
#[cfg(test)]
pub(super) fn set_last_frame(at: u32) {
    PACE_LAST.store(at, Ordering::Relaxed);
}

/// Snapshots asked for (`snap` steps) and not yet taken: THESEUS_SNAP_DIR/snap-<n>.bin, the
/// guest memory from 0x400000 to 0x700000 (a debugging aid for finding a game's variables).
pub(crate) static SNAP: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Take a snapshot if one was asked for.
pub(crate) fn take_snap(mem: &[u8]) {
    use std::sync::atomic::Ordering;
    static TAKEN: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let want = SNAP.load(Ordering::Relaxed);
    if TAKEN.load(Ordering::Relaxed) >= want {
        return;
    }
    TAKEN.store(want, Ordering::Relaxed);
    if let Ok(dir) = envvar::var("THESEUS_SNAP_DIR") {
        let _ = std::fs::write(format!("{dir}/snap-{want}.bin"), &mem[0x400000..0x700000]);
        log::warn!(
            "snapshot {want} at frame {}",
            FRAMES.load(Ordering::Relaxed)
        );
    }
}

const TAP_EVERY_MS: u32 = 2000;

/// Presented frames so far (dump_frame counts them).
pub(crate) static FRAMES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// THESEUS_EXIT_AFTER_FRAMES=<n> (native runs): exit normally once n frames have been presented
/// (0: off). Set by program::run; checked by dump_frame.
pub(crate) static EXIT_AFTER_FRAMES: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);

/// THESEUS_EXIT_AFTER_FRAMES's value: a frame count above 0, else None (unset, 0 or not a number).
pub(crate) fn parse_exit_after_frames(value: Option<&str>) -> Option<u64> {
    value?.trim().parse::<u64>().ok().filter(|&n| n > 0)
}

/// Whether the run should exit now that `presented` frames have been presented, with the limit
/// `limit` (0: no limit).
pub(crate) fn exit_after_frames_due(limit: u64, presented: u64) -> bool {
    limit != 0 && presented >= limit
}

#[cfg(test)]
mod focus_step_tests {
    use super::*;

    /// `deactivate` and `activate` (issue 1626) parse to the host's focus loss and return.
    #[test]
    fn focus_steps_parse() {
        let steps = parse("deactivate wait:3 activate");
        assert!(matches!(steps[0], Step::Focus(false)));
        assert!(matches!(steps[1], Step::Wait(3000)));
        assert!(matches!(steps[2], Step::Focus(true)));
    }
}

#[cfg(test)]
mod clock_step_tests {
    use super::*;

    /// `clock:frames[,CAP]` and `clock:wall` (issue 2644); a cap of 0 or not a number, or another
    /// clock, doesn't parse.
    #[test]
    fn clock_steps_parse() {
        let caps: Vec<Option<u32>> = [
            "clock:frames",
            "clock:frames,40",
            "clock:wall",
            "clock:frames,0",
            "clock:frames,x",
            "clock:hours",
        ]
        .iter()
        .map(|s| match parse(s).front() {
            Some(Step::Clock(cap)) => Some(*cap),
            _ => None,
        })
        .collect();
        assert_eq!(
            caps,
            [Some(PACE_CAP_MS), Some(40), Some(0), None, None, None]
        );
        assert_eq!(PACE_CAP_MS, 100);
    }

    /// A `clock:` step that doesn't parse refuses the whole script (issue 2683); another step
    /// that doesn't parse is only dropped.
    #[test]
    fn mistyped_clock_refuses_the_script() {
        assert!(parse("clock:frame wait:1 key:A").is_empty());
        assert!(parse("key:A clock:frames,0").is_empty());
        assert_eq!(parse("clock:frames wiat:1 key:A").len(), 2);
    }
}

#[cfg(test)]
mod exit_after_frames_tests {
    use super::*;

    /// THESEUS_EXIT_AFTER_FRAMES (issue 1200): the value parses to a frame count, and the run is
    /// due to exit on the frame that reaches it, not before; 0 or no value never exits.
    #[test]
    fn exit_after_frames() {
        assert_eq!(parse_exit_after_frames(Some("3000")), Some(3000));
        assert_eq!(parse_exit_after_frames(Some(" 12 ")), Some(12));
        assert_eq!(parse_exit_after_frames(Some("0")), None);
        assert_eq!(parse_exit_after_frames(Some("abc")), None);
        assert_eq!(parse_exit_after_frames(None), None);
        assert!(!exit_after_frames_due(3000, 2999));
        assert!(exit_after_frames_due(3000, 3000));
        assert!(exit_after_frames_due(3000, 3001));
        assert!(!exit_after_frames_due(0, 1_000_000));
    }
}
/// The pixel a waiting `until` step looks at, and the color last seen there (0xff000000 set
/// when seen).
static PIXEL_WANT: Mutex<Option<(u32, u32)>> = Mutex::new(None);
static PIXEL_SEEN: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// The pixel a waiting step wants from the next presented frame, if any.
pub(crate) fn pixel_wanted() -> Option<(u32, u32)> {
    *PIXEL_WANT.lock().unwrap()
}

/// Whether the script waits for a pixel now or will later (an until/tapuntil step to come):
/// natively, frames are read back while it does (window.rs frame_pixels_wanted), so the wait
/// sees every frame from its start.
pub(crate) fn pixels_wanted_ahead() -> bool {
    pixel_wanted().is_some()
        || SCRIPT
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .is_some_and(|s| s.steps.iter().any(|st| matches!(st, Step::Until { .. })))
}

/// The presented frame's color at the wanted pixel.
pub(crate) fn pixel_seen(rgb: u32) {
    PIXEL_SEEN.store(
        0xff00_0000 | (rgb & 0xff_ffff),
        std::sync::atomic::Ordering::Relaxed,
    );
}

/// A presented frame's part in a waiting `until` step (THESEUS_INPUT until:/tapuntil:): while
/// one waits, `read(x, y)` gives the frame's color (0xRRGGBB) at its pixel (the window's
/// coordinates, from the top left), None where it can't be read; with none waiting, `read`
/// isn't called. For the presents whose frames don't come back to the window (the browser's,
/// issue 2204); natively the window's copy of each frame feeds the wait (window.rs probe_pixel).
pub(crate) fn probe_present(read: impl FnOnce(u32, u32) -> Option<u32>) {
    if let Some((x, y)) = pixel_wanted()
        && let Some(rgb) = read(x, y)
    {
        pixel_seen(rgb);
    }
}

#[cfg(test)]
mod probe_present_tests {
    use super::*;

    /// An `until` step ends once a present reads its color at its pixel (issue 2204), and not
    /// before: a present reading another color, or nothing, leaves it waiting.
    #[test]
    fn probe_present_ends_until() {
        crate::test_util::in_own_process(
            concat!(module_path!(), "::probe_present_ends_until"),
            || {
                let _ctx = crate::test_util::context();
                probe_present(|_, _| panic!("read with no wait on"));
                push("until:3,4,ff0000");
                due_events();
                assert_eq!(pixel_wanted(), Some((3, 4)));
                let mut at = None;
                probe_present(|x, y| {
                    at = Some((x, y));
                    Some(0x00_ff00)
                });
                assert_eq!(at, Some((3, 4)), "the step's pixel is read");
                due_events();
                assert_eq!(pixel_wanted(), Some((3, 4)), "another color: still waiting");
                probe_present(|_, _| None);
                due_events();
                assert_eq!(pixel_wanted(), Some((3, 4)), "nothing read: still waiting");
                probe_present(|_, _| Some(0xff_0000));
                due_events();
                assert_eq!(pixel_wanted(), None, "the color: the step is done");
                probe_present(|_, _| panic!("read after the wait"));
            },
        );
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Press {
    Down,
    Up,
    Both,
}

struct Script {
    steps: VecDeque<Step>,
    /// Script time (ms): host time, except that a gap between two polls counts as at most
    /// MAX_GAP_MS. A process that was stopped meanwhile (a frozen cgroup, a debugger) didn't run
    /// the game either, so the steps keep their timing relative to the game. After `clock:frames`
    /// the route clock's time (PACE_MS).
    clock: u32,
    last_poll: u32,
    next_at: u32,
    mouse: (u32, u32),
}

const MAX_GAP_MS: u32 = 1000;

static SCRIPT: Mutex<Option<Script>> = Mutex::new(None);
/// True until `due_events` confirms `SCRIPT` is initialized with no remaining steps; set back to
/// true by `push`. Lets `poll_host` skip locking `user32` when no scripted steps are pending.
static HAS_SCRIPT: AtomicBool = AtomicBool::new(true);

pub(super) fn may_have_due() -> bool {
    HAS_SCRIPT.load(Ordering::Acquire)
}

/// (vkey, scancode, extended) for a key name.
fn key(name: &str) -> Option<(u8, u8, bool)> {
    Some(match name {
        "Escape" => (0x1b, 0x01, false),
        "Shift" => (0xa0, 0x2a, false),
        "BackSpace" => (0x08, 0x0e, false),
        "Tab" => (0x09, 0x0f, false),
        "minus" => (0xbd, 0x0c, false),
        "Control" => (0xa2, 0x1d, false),
        "Return" => (0x0d, 0x1c, false),
        "space" => (0x20, 0x39, false),
        "grave" => (0xc0, 0x29, false),
        "Scroll_Lock" => (0x91, 0x46, false),
        "Up" => (0x26, 0x48, true),
        "Down" => (0x28, 0x50, true),
        "Left" => (0x25, 0x4b, true),
        "Right" => (0x27, 0x4d, true),
        f if f.starts_with('F') && f.len() > 1 => {
            let n: u8 = f[1..].parse().ok().filter(|n| (1..=12).contains(n))?;
            let scan = if n <= 10 { 0x3a + n } else { 0x57 + n - 11 };
            (0x6f + n, scan, false)
        }
        c if c.len() == 1 && c.as_bytes()[0].is_ascii_alphanumeric() => {
            let c = c.as_bytes()[0].to_ascii_uppercase();
            // PC set-1 scan codes for the QWERTY rows.
            const ROWS: [(&[u8], u8); 4] = [
                (b"1234567890", 0x02),
                (b"QWERTYUIOP", 0x10),
                (b"ASDFGHJKL", 0x1e),
                (b"ZXCVBNM", 0x2c),
            ];
            let scan = ROWS
                .iter()
                .find_map(|(row, base)| row.iter().position(|&k| k == c).map(|i| base + i as u8))?;
            (c, scan, false)
        }
        _ => return None,
    })
}

fn parse(spec: &str) -> VecDeque<Step> {
    let mut steps = VecDeque::new();
    for tok in spec.split_whitespace() {
        let (cmd, arg) = tok.split_once(':').unwrap_or((tok, ""));
        let step = match cmd {
            "wait" => arg
                .parse::<f64>()
                .ok()
                .map(|s| Step::Wait((s * 1000.0) as u32)),
            "move" => arg
                .split_once(',')
                .and_then(|(x, y)| Some(Step::Move(x.parse().ok()?, y.parse().ok()?))),
            "click" => Some(Step::Click(MouseButton::Left)),
            "rclick" => Some(Step::Click(MouseButton::Right)),
            "press" => Some(Step::MousePress(MouseButton::Left, true)),
            "release" => Some(Step::MousePress(MouseButton::Left, false)),
            "rpress" => Some(Step::MousePress(MouseButton::Right, true)),
            "rrelease" => Some(Step::MousePress(MouseButton::Right, false)),
            "key" | "down" | "up" => {
                let press = match cmd {
                    "down" => Press::Down,
                    "up" => Press::Up,
                    _ => Press::Both,
                };
                key(arg).map(|(v, s, e)| Step::Key(v, s, e, press))
            }
            "look" => arg
                .split_once(',')
                .and_then(|(x, y)| Some(Step::Look(x.parse().ok()?, y.parse().ok()?))),
            "tap" | "point" | "to" => {
                let (home, click) = (cmd != "to", cmd == "tap");
                arg.split_once(',').and_then(|(x, y)| {
                    Some(Step::To(x.parse().ok()?, y.parse().ok()?, home, click))
                })
            }
            "wheel" => arg.parse().ok().map(Step::Wheel),
            "frames" => arg.parse().ok().map(|n| Step::Frames(n, None)),
            "snap" => Some(Step::Snap),
            "clock" => match arg {
                "wall" => Some(Step::Clock(0)),
                "frames" => Some(Step::Clock(PACE_CAP_MS)),
                _ => arg
                    .strip_prefix("frames,")
                    .and_then(|cap| cap.parse::<u32>().ok())
                    .filter(|&cap| cap > 0)
                    .map(Step::Clock),
            },
            "deactivate" => Some(Step::Focus(false)),
            "activate" => Some(Step::Focus(true)),
            "view" => arg
                .split_once(',')
                .and_then(|(x, y)| Some(Step::View(x.parse().ok()?, y.parse().ok()?))),
            "until" | "tapuntil" => {
                // The color is hex: parse it apart from the coordinates.
                let rgb = arg
                    .rsplit(',')
                    .next()
                    .and_then(|c| u32::from_str_radix(c, 16).ok());
                let coords: Vec<i64> = arg
                    .split(',')
                    .rev()
                    .skip(1)
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                    .filter_map(|v| v.parse().ok())
                    .collect();
                match (cmd, coords.as_slice(), rgb) {
                    ("until", [x, y], Some(rgb)) => Some(Step::Until {
                        x: *x as u32,
                        y: *y as u32,
                        rgb,
                        tap: None,
                        last_tap: None,
                    }),
                    ("tapuntil", [tx, ty, x, y], Some(rgb)) => Some(Step::Until {
                        x: *x as u32,
                        y: *y as u32,
                        rgb,
                        tap: Some((*tx as i32, *ty as i32)),
                        last_tap: None,
                    }),
                    _ => None,
                }
            }
            _ => None,
        };
        match step {
            Some(s) => steps.push_back(s),
            // A route written for the route clock would run on host time without it: the whole
            // script is refused (issue 2683).
            None if cmd == "clock" => {
                log::error!("THESEUS_INPUT: can't parse {tok:?}: no scripted input");
                return VecDeque::new();
            }
            None => log::warn!("THESEUS_INPUT: can't parse {tok:?}"),
        }
    }
    steps
}

/// The script from THESEUS_INPUT, its time starting now.
fn new_script(host_now: u32) -> Script {
    let start = host_now;
    Script {
        steps: host::env_var("THESEUS_INPUT")
            .map(|s| parse(&s))
            .unwrap_or_default(),
        clock: start,
        last_poll: host_now,
        next_at: start,
        mouse: (0, 0),
    }
}

/// Queue more steps (THESEUS_INPUT syntax) after those left: the test bots' actions (bot.rs).
/// Steps queued when none are left start now.
pub fn push(text: &str) {
    let mut guard = SCRIPT.lock().unwrap();
    let now = host::host().time();
    let script = guard.get_or_insert_with(|| new_script(now));
    if script.steps.is_empty() {
        // The route clock ended with the steps before these (due_events).
        script.clock = now;
        script.last_poll = now;
        script.next_at = now;
    }
    script.steps.extend(parse(text));
    if !script.steps.is_empty() {
        HAS_SCRIPT.store(true, Ordering::Release);
    }
}

/// The scripted events due now.
pub fn due_events() -> Vec<Message> {
    let mut guard = SCRIPT.lock().unwrap();
    // Called on every message poll: without steps left, don't read the clock (in a browser
    // that is a call out to JavaScript).
    if guard.as_ref().is_some_and(|s| s.steps.is_empty()) {
        HAS_SCRIPT.store(false, Ordering::Release);
        return Vec::new();
    }
    let host_now = host::host().time();
    let script = guard.get_or_insert_with(|| new_script(host_now));
    if PACE_CAP.load(Ordering::Relaxed) != 0 {
        script.clock = PACE_MS.load(Ordering::Relaxed);
    } else {
        script.clock += host_now.wrapping_sub(script.last_poll).min(MAX_GAP_MS);
    }
    script.last_poll = host_now;
    let now = script.clock;
    let mut out = Vec::new();
    while now >= script.next_at {
        // Steps that wait for the game stay at the front until it is ready.
        match script.steps.front_mut() {
            Some(Step::Frames(n, until)) => {
                let frames = FRAMES.load(std::sync::atomic::Ordering::Relaxed);
                let target = *until.get_or_insert(frames + *n);
                if frames < target {
                    break;
                }
                script.steps.pop_front();
                // The waits after a gate count from when it opened.
                script.next_at = now;
                log::info!("THESEUS_INPUT: frame {frames} at {now} ms");
                continue;
            }
            Some(Step::Until {
                x,
                y,
                rgb,
                tap,
                last_tap,
            }) => {
                let seen = PIXEL_SEEN.load(std::sync::atomic::Ordering::Relaxed);
                let want = Some((*x, *y));
                let mut w = PIXEL_WANT.lock().unwrap();
                if *w != want {
                    // A new wait: what was seen before was another pixel's.
                    *w = want;
                    PIXEL_SEEN.store(0, std::sync::atomic::Ordering::Relaxed);
                } else if seen == 0xff00_0000 | *rgb {
                    *w = None;
                    drop(w);
                    script.steps.pop_front();
                    script.next_at = now;
                    log::info!("THESEUS_INPUT: pixel matched at {now} ms");
                    runtime::interrupt::input_matched();
                    continue;
                }
                drop(w);
                if let Some((tx, ty)) = *tap {
                    if last_tap.is_none_or(|t| now.wrapping_sub(t) >= TAP_EVERY_MS) {
                        *last_tap = Some(now);
                        let at = (host::AT_CURSOR, host::AT_CURSOR);
                        out.push(Message::MouseTo {
                            x: tx,
                            y: ty,
                            home: true,
                        });
                        out.push(Message::MouseDown(MouseMessage {
                            x: at.0,
                            y: at.1,
                            button: MouseButton::Left,
                            buttons: MouseButton::Left,
                            time: None,
                        }));
                        out.push(Message::MouseUp(MouseMessage {
                            x: at.0,
                            y: at.1,
                            button: MouseButton::Left,
                            buttons: MouseButton::empty(),
                            time: None,
                        }));
                    }
                }
                break;
            }
            _ => {}
        }
        let Some(step) = script.steps.pop_front() else {
            break;
        };
        let mouse = |button, buttons, (x, y): (u32, u32)| MouseMessage {
            x,
            y,
            button,
            buttons,
            time: None,
        };
        match step {
            // On the route clock from when the wait was due, so waits don't add up a frame's
            // lateness each (issue 2644); on host time from now, as before.
            // A wait too long for the clock (`wait:inf`) stays pending rather than wrapping
            // round to now (issue 2683).
            Step::Wait(ms) if PACE_CAP.load(Ordering::Relaxed) != 0 => {
                script.next_at = script.next_at.saturating_add(ms)
            }
            Step::Wait(ms) => script.next_at = now.saturating_add(ms),
            Step::Clock(cap) => {
                if cap != 0 {
                    PACE_MS.store(now, Ordering::Relaxed);
                    PACE_LAST.store(NO_FRAME, Ordering::Relaxed);
                }
                // Release after the two stores above: frame_presented sees them with the cap.
                PACE_CAP.store(cap, Ordering::Release);
                log::info!(
                    "THESEUS_INPUT: clock: {} at {now} ms",
                    if cap != 0 {
                        format!("frames, cap {cap} ms")
                    } else {
                        "wall".into()
                    }
                );
            }
            Step::Move(x, y) => {
                script.mouse = (x, y);
                out.push(Message::MouseMove(mouse(
                    MouseButton::empty(),
                    MouseButton::empty(),
                    (x, y),
                )));
            }
            Step::Click(button) => {
                out.push(Message::MouseDown(mouse(button, button, script.mouse)));
                out.push(Message::MouseUp(mouse(
                    button,
                    MouseButton::empty(),
                    script.mouse,
                )));
            }
            Step::MousePress(button, down) => {
                let held = if down { button } else { MouseButton::empty() };
                let m = mouse(button, held, script.mouse);
                out.push(if down {
                    Message::MouseDown(m)
                } else {
                    Message::MouseUp(m)
                });
            }
            Step::Key(vkey, scancode, extended, press) => {
                let k = || KeyMessage {
                    scancode,
                    vkey,
                    extended,
                    repeat: false,
                    time: None,
                };
                if press != Press::Up {
                    out.push(Message::KeyDown(k()));
                }
                if press != Press::Down {
                    out.push(Message::KeyUp(k()));
                }
            }
            Step::Look(dx, dy) => out.push(Message::MouseMotion(dx, dy)),
            Step::To(x, y, home, click) => {
                out.push(Message::MouseTo { x, y, home });
                if click {
                    let at = (host::AT_CURSOR, host::AT_CURSOR);
                    out.push(Message::MouseDown(mouse(
                        MouseButton::Left,
                        MouseButton::Left,
                        at,
                    )));
                    out.push(Message::MouseUp(mouse(
                        MouseButton::Left,
                        MouseButton::empty(),
                        at,
                    )));
                }
            }
            Step::Wheel(n) => out.push(Message::MouseWheel(120 * n)),
            Step::View(dx, dy) => out.push(Message::ViewScroll(dx, dy)),
            Step::Focus(true) => out.push(Message::Activate),
            Step::Focus(false) => out.push(Message::Deactivate),
            Step::Snap => {
                SNAP.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            Step::Frames(..) | Step::Until { .. } => unreachable!(),
        }
        log::info!("THESEUS_INPUT: step at {now} ms (host clock {host_now} ms)");
    }
    // The route clock ends with the route: steps pushed later (bot.rs) run on host time, and
    // presents stop reading the host clock (issue 2683).
    if script.steps.is_empty() {
        HAS_SCRIPT.store(false, Ordering::Release);
        if PACE_CAP.swap(0, Ordering::Relaxed) != 0 {
            log::info!("THESEUS_INPUT: steps done at {now} ms; clock: wall");
        }
    }
    out
}
