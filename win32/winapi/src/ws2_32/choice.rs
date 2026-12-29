//! Which network a program gets when a person launches it (deusex-web plans/NETWORK.md,
//! section 5). The library on its own has the null network, so tests and tools need nothing; from
//! step 4 on a launcher calls `launcher_asks_for_network` before the program's first
//! instruction.

use crate::wsock32::Net;
use std::sync::OnceLock;

/// The variables the choice is made from; `vclock`, `replay` and `deterministic` say that the
/// run must repeat itself.
#[derive(Default)]
struct Vars<'a> {
    net: Option<&'a str>,
    headless: Option<&'a str>,
    unattended: Option<&'a str>,
    /// Coding agents set these two.
    claude_code: Option<&'a str>,
    ai_agent: Option<&'a str>,
    /// A build service's.
    ci: Option<&'a str>,
    /// The run's shell was reached from another machine.
    ssh_connection: Option<&'a str>,
    video_driver: Option<&'a str>,
    /// SDL3's name for it.
    video_driver3: Option<&'a str>,
    display: Option<&'a str>,
    wayland: Option<&'a str>,
    /// The host shows windows only through one of these two (Linux; not macOS).
    needs_display: bool,
    vclock: bool,
    replay: bool,
    deterministic: bool,
    bot: bool,
}

/// An X server of this number or above is nobody's screen.
const FIRST_UNWATCHED_DISPLAY: u32 = 90;

/// The display's number: after the last colon, up to the dot.
fn display_number(display: &str) -> Option<u32> {
    let (_, after) = display.rsplit_once(':')?;
    after.split('.').next()?.parse().ok()
}

fn hidden_driver(list: Option<&str>) -> Option<&str> {
    list?
        .split(',')
        .map(str::trim)
        .find(|d| d.eq_ignore_ascii_case("dummy") || d.eq_ignore_ascii_case("offscreen"))
}

/// What shows that nobody is at this run.
fn nobody(v: &Vars) -> Option<String> {
    use crate::user32::unattended_of;
    if unattended_of(v.headless, None, None) {
        return Some("THESEUS_HEADLESS".into());
    }
    if unattended_of(None, v.unattended, None) {
        return Some("THESEUS_UNATTENDED".into());
    }
    let set = |value: Option<&str>| value.is_some_and(|v| !v.is_empty());
    let markers = [
        ("CLAUDECODE", v.claude_code),
        ("AI_AGENT", v.ai_agent),
        ("CI", v.ci),
        ("SSH_CONNECTION", v.ssh_connection),
    ];
    if let Some((name, _)) = markers.into_iter().find(|marker| set(marker.1)) {
        return Some(name.into());
    }
    for (name, list) in [
        ("SDL_VIDEODRIVER", v.video_driver),
        ("SDL_VIDEO_DRIVER", v.video_driver3),
    ] {
        if let Some(driver) = hidden_driver(list) {
            return Some(format!("{name} {driver}"));
        }
    }
    if let Some(d) = v
        .display
        .filter(|d| display_number(d).is_some_and(|n| n >= FIRST_UNWATCHED_DISPLAY))
    {
        return Some(format!("DISPLAY {d}"));
    }
    // A service or a job without a screen.
    (v.needs_display && !set(v.display) && !set(v.wayland)).then(|| "no display".into())
}

/// The network for a launched program, and why.
fn choose(v: &Vars) -> (Net, String) {
    if let Some(net) = v.net {
        let net = Net::named(net).unwrap_or_else(|| {
            log::warn!("THESEUS_NET={net:?} is not a network here: the null network");
            Net::Null
        });
        return (net, "THESEUS_NET".into());
    }
    if let Some(why) = nobody(v) {
        return (Net::Counted, format!("unattended: {why}"));
    }
    let repeats = [
        (v.vclock, "virtual clock"),
        (v.replay, "replay"),
        (v.deterministic, "deterministic turns"),
        (v.bot, "a test bot"),
    ];
    if let Some((_, why)) = repeats.into_iter().find(|r| r.0) {
        return (Net::Counted, why.into());
    }
    (Net::Host, "attended".into())
}

static ASKED: OnceLock<(Net, String)> = OnceLock::new();

/// A person's launcher asks for the network: the host's, unless THESEUS_NET says otherwise or
/// the run is unattended or must repeat itself. Called before the program's first instruction;
/// the first call decides.
///
/// The launchers call it from step 4 on. Until then a program gets the host's network only with
/// THESEUS_NET=host.
pub fn launcher_asks_for_network() {
    ASKED.get_or_init(|| {
        let var = host::env_var;
        let [
            net,
            headless,
            unattended,
            claude_code,
            ai_agent,
            ci,
            ssh_connection,
            video_driver,
            video_driver3,
            display,
            wayland,
        ] = [
            var("THESEUS_NET"),
            var("THESEUS_HEADLESS"),
            var("THESEUS_UNATTENDED"),
            var("CLAUDECODE"),
            var("AI_AGENT"),
            var("CI"),
            var("SSH_CONNECTION"),
            var("SDL_VIDEODRIVER"),
            var("SDL_VIDEO_DRIVER"),
            var("DISPLAY"),
            var("WAYLAND_DISPLAY"),
        ];
        choose(&Vars {
            net: net.as_deref(),
            headless: headless.as_deref(),
            unattended: unattended.as_deref(),
            claude_code: claude_code.as_deref(),
            ai_agent: ai_agent.as_deref(),
            ci: ci.as_deref(),
            ssh_connection: ssh_connection.as_deref(),
            video_driver: video_driver.as_deref(),
            video_driver3: video_driver3.as_deref(),
            display: display.as_deref(),
            wayland: wayland.as_deref(),
            needs_display: cfg!(all(
                unix,
                not(target_vendor = "apple"),
                not(target_family = "wasm")
            )),
            vclock: var("THESEUS_VCLOCK").is_some(),
            replay: var("THESEUS_REPLAY").is_some() || var("THESEUS_REPLAY_CAPTURE").is_some(),
            deterministic: crate::gil::deterministic_asked(),
            bot: var("THESEUS_BOT").is_some_and(|p| !p.is_empty()),
        })
    });
}

/// The launcher's choice, if one asked.
pub(crate) fn asked() -> Option<(Net, String)> {
    ASKED.get().cloned()
}

#[cfg(test)]
#[path = "tests_net_choice.rs"]
mod tests;
