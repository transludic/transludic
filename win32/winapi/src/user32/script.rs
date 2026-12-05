//! THESEUS_INPUT (see host::env_var): scripted input for headless runs, in the syntax tools/xinput.py
//! uses for the Wine baseline, e.g. "wait:20 move:320,240 click wait:2 key:Escape".
//! `wait:S` delays the steps after it by S seconds; the others run when reached. `click` and
//! `rclick` press and release the left or right button where the cursor is. `key:K`
//! presses and releases K; `down:K` and `up:K` hold and release it; `look:DX,DY` is relative
//! mouse motion (as under a browser's pointer lock). `tap:X,Y` is a touch: MouseTo (X,Y),
//! homing, then a click at the cursor; `point:X,Y` the same without the click; `to:X,Y` a
//! MouseTo without homing; `wheel:N` turns the
//! wheel N notches. The events enter the same queue as real host input.

use std::collections::VecDeque;
use std::sync::Mutex;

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
    /// the game either, so the steps keep their timing relative to the game.
    clock: u32,
    last_poll: u32,
    next_at: u32,
    mouse: (u32, u32),
}

const MAX_GAP_MS: u32 = 1000;

static SCRIPT: Mutex<Option<Script>> = Mutex::new(None);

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
            _ => None,
        };
        match step {
            Some(s) => steps.push_back(s),
            None => log::warn!("THESEUS_INPUT: can't parse {tok:?}"),
        }
    }
    steps
}

/// The scripted events due now.
pub fn due_events() -> Vec<Message> {
    let mut guard = SCRIPT.lock().unwrap();
    // Called on every message poll: without steps left, don't read the clock (in a browser
    // that is a call out to JavaScript).
    if guard.as_ref().is_some_and(|s| s.steps.is_empty()) {
        return Vec::new();
    }
    let host_now = host::host().time();
    let script = guard.get_or_insert_with(|| Script {
        steps: host::env_var("THESEUS_INPUT")
            .map(|s| parse(&s))
            .unwrap_or_default(),
        clock: host_now,
        last_poll: host_now,
        next_at: host_now,
        mouse: (0, 0),
    });
    script.clock += host_now.wrapping_sub(script.last_poll).min(MAX_GAP_MS);
    script.last_poll = host_now;
    let now = script.clock;
    let mut out = Vec::new();
    while now >= script.next_at {
        let Some(step) = script.steps.pop_front() else {
            break;
        };
        let mouse = |button, buttons, (x, y): (u32, u32)| MouseMessage {
            x,
            y,
            button,
            buttons,
        };
        match step {
            Step::Wait(ms) => script.next_at = now + ms,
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
        }
        log::info!("THESEUS_INPUT: step at {now} ms (host clock {host_now} ms)");
    }
    out
}
