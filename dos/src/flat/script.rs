//! THESEUS_INPUT: scripted input for headless runs, in the syntax winapi's script uses (times
//! are the program's: timer interrupts delivered):
//! `wait:S` delays the steps after it by S seconds; `key:K` presses and releases K (held for
//! KEY_HOLD_MS, so a program polling its key table once a frame sees it); `down:K` and `up:K` hold and release
//! it; `look:DX,DY` is relative mouse motion; `to:X,Y` is a finger landing at pixel (X, Y) of the
//! frame (host::Message::MouseTo, homed, as the web page sends for a touch); `click` and `rclick`
//! press and release a mouse button.

use std::collections::VecDeque;
use std::sync::Mutex;

use host::{KeyMessage, Message, MouseButton, MouseMessage};

enum Step {
    Wait(u32),
    Key(u8, bool, bool),
    Look(i32, i32),
    To(i32, i32),
    Button(MouseButton, bool),
}

struct Script {
    steps: VecDeque<Step>,
    next_at: u32,
}

/// How long `key:K` holds the key: longer than a slow frame.
const KEY_HOLD_MS: u32 = 1000;

static SCRIPT: Mutex<Option<Script>> = Mutex::new(None);

/// (scancode, extended) for a key name.
fn key(name: &str) -> Option<(u8, bool)> {
    Some(match name {
        "Escape" => (0x01, false),
        "BackSpace" => (0x0e, false),
        "Tab" => (0x0f, false),
        "Return" => (0x1c, false),
        "Control" => (0x1d, false),
        "Shift" => (0x2a, false),
        "Alt" => (0x38, false),
        "space" => (0x39, false),
        "minus" => (0x0c, false),
        "equal" => (0x0d, false),
        "grave" => (0x29, false),
        "Up" => (0x48, true),
        "Down" => (0x50, true),
        "Left" => (0x4b, true),
        "Right" => (0x4d, true),
        "Home" => (0x47, true),
        "End" => (0x4f, true),
        "PageUp" => (0x49, true),
        "PageDown" => (0x51, true),
        "Insert" => (0x52, true),
        "Delete" => (0x53, true),
        "KP_Enter" => (0x1c, true),
        f if f.starts_with('F') && f.len() > 1 => {
            let n: u8 = f[1..].parse().ok().filter(|n| (1..=12).contains(n))?;
            (if n <= 10 { 0x3a + n } else { 0x57 + n - 11 }, false)
        }
        c if c.len() == 1 && c.as_bytes()[0].is_ascii_alphanumeric() => {
            let c = c.as_bytes()[0].to_ascii_uppercase();
            const ROWS: [(&[u8], u8); 4] = [
                (b"1234567890", 0x02),
                (b"QWERTYUIOP", 0x10),
                (b"ASDFGHJKL", 0x1e),
                (b"ZXCVBNM", 0x2c),
            ];
            let scan = ROWS
                .iter()
                .find_map(|(row, base)| row.iter().position(|&k| k == c).map(|i| base + i as u8))?;
            (scan, false)
        }
        _ => return None,
    })
}

fn parse(spec: &str) -> VecDeque<Step> {
    let mut steps = VecDeque::new();
    for tok in spec.split_whitespace() {
        let (cmd, arg) = tok.split_once(':').unwrap_or((tok, ""));
        match cmd {
            "wait" => match arg.parse::<f64>() {
                Ok(s) => steps.push_back(Step::Wait((s * 1000.0) as u32)),
                Err(_) => log::warn!("THESEUS_INPUT: can't parse {tok:?}"),
            },
            "key" | "down" | "up" => match key(arg) {
                Some((s, e)) => {
                    if cmd != "up" {
                        steps.push_back(Step::Key(s, e, true));
                    }
                    if cmd == "key" {
                        steps.push_back(Step::Wait(KEY_HOLD_MS));
                    }
                    if cmd != "down" {
                        steps.push_back(Step::Key(s, e, false));
                    }
                }
                None => log::warn!("THESEUS_INPUT: unknown key {arg:?}"),
            },
            "look" | "to" => match arg
                .split_once(',')
                .and_then(|(x, y)| Some((x.parse().ok()?, y.parse().ok()?)))
            {
                Some((x, y)) if cmd == "to" => steps.push_back(Step::To(x, y)),
                Some((x, y)) => steps.push_back(Step::Look(x, y)),
                None => log::warn!("THESEUS_INPUT: can't parse {tok:?}"),
            },
            "click" | "rclick" => {
                let b = if cmd == "click" {
                    MouseButton::Left
                } else {
                    MouseButton::Right
                };
                steps.push_back(Step::Button(b, true));
                steps.push_back(Step::Wait(100));
                steps.push_back(Step::Button(b, false));
            }
            _ => log::warn!("THESEUS_INPUT: can't parse {tok:?}"),
        }
    }
    steps
}

/// The scripted events due now.
/// The scripted events due at `now`, the program's time in ms (so a stopped or slow run
/// keeps the script in step with the program).
pub fn due_events(now: u32) -> Vec<Message> {
    let mut guard = SCRIPT.lock().unwrap();
    if guard.is_none() {
        let Some(spec) = host::env_var("THESEUS_INPUT") else {
            *guard = Some(Script {
                steps: VecDeque::new(),
                next_at: 0,
            });
            return Vec::new();
        };
        *guard = Some(Script {
            steps: parse(&spec),
            next_at: now,
        });
    }
    let s = guard.as_mut().unwrap();
    let mut out = Vec::new();
    if s.steps.is_empty() {
        return out;
    }
    while let Some(step) = s.steps.front() {
        if (now.wrapping_sub(s.next_at) as i32) < 0 {
            break;
        }
        match *step {
            Step::Wait(ms) => s.next_at = now + ms,
            Step::Key(scancode, extended, down) => {
                log::info!(
                    "THESEUS_INPUT: key {scancode:02x} {}",
                    if down { "down" } else { "up" }
                );
                let k = KeyMessage {
                    scancode,
                    vkey: 0,
                    extended,
                    repeat: false,
                    time: None,
                };
                out.push(if down {
                    Message::KeyDown(k)
                } else {
                    Message::KeyUp(k)
                });
            }
            Step::Look(x, y) => out.push(Message::MouseMotion(x, y)),
            Step::To(x, y) => out.push(Message::MouseTo { x, y, home: true }),
            Step::Button(b, down) => {
                let m = MouseMessage {
                    x: host::AT_CURSOR,
                    y: host::AT_CURSOR,
                    button: b,
                    buttons: if down { b } else { MouseButton::empty() },
                    time: None,
                };
                out.push(if down {
                    Message::MouseDown(m)
                } else {
                    Message::MouseUp(m)
                });
            }
        }
        s.steps.pop_front();
    }
    out
}
