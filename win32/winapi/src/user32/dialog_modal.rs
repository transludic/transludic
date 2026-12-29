// provenance-default: wine-informed (own structure, 2026-12-13 dlgmodal slice 2; behaviour from Wine's dlls/user32/dialog.c DIALOG_DoDialogBox, DialogBoxIndirectParamAorW, EndDialog)
//! Modal dialogs: DialogBoxParam/DialogBoxIndirectParam make the dialog (dialog_create), disable
//! its owner, and run a message loop until the dialog procedure calls EndDialog; EndDialog's
//! result is returned.
//!
//! THE SWITCH (coordinator ruling 2026-12-13; default flipped to real 2026-12-14 at the user's
//! request of 12-13: players get the real 9x-style dialog in the canvas, never a made-up answer).
//! THESEUS_DIALOG (host::env_var: the page's ?env. too) picks the mode:
//! - unset or "real": the real loop. Drawn in the canvas (dialog_canvas::wanted) and answered by
//!   the player, unless the run is unattended (`unattended`: THESEUS_HEADLESS, SDL's dummy video
//!   driver, or THESEUS_UNATTENDED, the page's flag under browser automation) or
//!   THESEUS_DIALOG_AUTO is set without THESEUS_DIALOG=real: then it is the strict auto-answer
//!   mode below (nobody can see the dialog, so it must never wait silently).
//! - "fake": the explicit opt-out for headless or bot runs that need the old answer (dialog.rs's
//!   default push button's id, the procedure never run, logged faked).
//! THESEUS_DIALOG_AUTO=<template>:<button>[,...] answers dialogs: <template> is the
//! template's name or "#<id>" (an in-memory template's caption, or "#indirect" without one;
//! "*" for any), <button> a control id (decimal or 0x hex) or its text; the button is
//! clicked (WM_COMMAND BN_CLICKED posted to the dialog), so the game's own procedure ends the
//! dialog: no result is made up. In the strict mode a dialog no rule answers, or one that doesn't
//! end after its click, fails fast: a logged fatal and -1 (DialogBox's failure), never a silent
//! wait. Games whose first run shows a setup or safe-mode dialog they don't show on Windows need
//! their config staged (Deus Ex: issue 1692).

use runtime::Context;

use crate::{Ptr, user32::HWND};

const WS_CHILD: u32 = 0x4000_0000;
const WS_POPUP: u32 = 0x8000_0000;
const WM_QUIT: u32 = 0x0012;
const WM_COMMAND: u32 = 0x0111;
const WM_TIMER: u32 = 0x0113;
const PM_REMOVE: u32 = 1;
const SW_SHOWNORMAL: u32 = 1;
const WM_ENTERIDLE: u32 = 0x0121;
const MSGF_DIALOGBOX: u32 = 0;
const DS_NOIDLEMSG: u32 = 0x100;
/// How long an auto-answered dialog may take to end after its click, an unanswered one in
/// strict mode to end by itself after it is shown, and one in either mode to be shown (its queue
/// to go empty) after its loop begins, in ns of the program's
/// clock (idle::clock_ns: the host's time, as GetTickCount's; std's Instant isn't on the web).
const AUTO_END_WITHIN_NS: u64 = 5_000_000_000;

/// AUTO_END_WITHIN_NS; tests may shorten it (each runs in its own process).
#[cfg(test)]
pub(crate) static TEST_DEADLINE_NS: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(AUTO_END_WITHIN_NS);

fn deadline_ns() -> u64 {
    #[cfg(test)]
    return TEST_DEADLINE_NS.load(std::sync::atomic::Ordering::Relaxed);
    #[cfg(not(test))]
    AUTO_END_WITHIN_NS
}

/// How DialogBox runs (see THE SWITCH above).
#[derive(Debug, PartialEq)]
pub(crate) enum Mode {
    /// The old answer, without the dialog (dialog.rs dialog_box).
    Fake,
    /// The real loop; THESEUS_DIALOG_AUTO's rules click buttons, and a dialog none answers
    /// fails fast when `strict` (THESEUS_DIALOG_AUTO without THESEUS_DIALOG=real).
    Real { rules: Vec<Rule>, strict: bool },
}

#[derive(Debug, PartialEq)]
pub(crate) struct Rule {
    /// The template's name ("#104", "IDD_ABOUT"), or None for any.
    template: Option<String>,
    button: Button,
}

#[derive(Debug, PartialEq)]
enum Button {
    Id(u32),
    Text(String),
}

/// THESEUS_DIALOG's value, lowercased (host::env_var: the environment, or the page's ?env.).
fn switch_value() -> String {
    host::env_var("THESEUS_DIALOG")
        .unwrap_or_default()
        .to_ascii_lowercase()
}

/// An unattended run: nobody to answer a dialog, so the real loop must never wait for a click.
/// - THESEUS_HEADLESS: no window, no input;
/// - SDL's dummy video driver (SDL_VIDEODRIVER=dummy): the window exists but is never shown;
///   every *_iter.sh and smoke harness runs that way, with or without THESEUS_HEADLESS;
/// - THESEUS_UNATTENDED (not empty or "0"): the web page sets it under browser automation
///   (navigator.webdriver: Playwright, WebDriver), where nobody taps the canvas.
///
/// A player's run (a real video driver, an ordinary browser) is never unattended.
pub(crate) fn unattended() -> bool {
    unattended_of(
        host::env_var("THESEUS_HEADLESS").as_deref(),
        host::env_var("THESEUS_UNATTENDED").as_deref(),
        host::env_var("SDL_VIDEODRIVER").as_deref(),
    )
}

/// `unattended` of the three variables' values.
pub(crate) fn unattended_of(
    headless: Option<&str>,
    unattended: Option<&str>,
    video_driver: Option<&str>,
) -> bool {
    headless.is_some_and(|v| !v.is_empty())
        || unattended.is_some_and(|v| !v.is_empty() && v != "0")
        || video_driver.is_some_and(|v| v.eq_ignore_ascii_case("dummy"))
}

/// THE SWITCH (see the module comment): the mode from THESEUS_DIALOG, THESEUS_DIALOG_AUTO and
/// THESEUS_HEADLESS.
pub(crate) fn mode() -> Mode {
    let v = switch_value();
    if v == "fake" {
        return Mode::Fake;
    }
    let auto = host::env_var("THESEUS_DIALOG_AUTO");
    let strict = v != "real" && (auto.is_some() || unattended());
    Mode::Real {
        rules: auto.as_deref().map(parse_rules).unwrap_or_default(),
        strict,
    }
}

/// Whether THE SWITCH runs the real loop (mode() isn't Fake), without parsing the rules: cheap
/// enough for every button click (dialog_canvas::button_proc).
pub(crate) fn real_loop() -> bool {
    switch_value() != "fake"
}

/// Whether the real loop draws its dialogs in the canvas for the player (mode() is Real and not
/// strict), without parsing the rules (dialog_canvas::wanted).
pub(crate) fn drawn() -> bool {
    match switch_value().as_str() {
        "fake" => false,
        "real" => true,
        _ => host::env_var("THESEUS_DIALOG_AUTO").is_none() && !unattended(),
    }
}

/// "<template>:<button>" rules, comma separated; malformed ones logged and skipped.
pub(crate) fn parse_rules(s: &str) -> Vec<Rule> {
    s.split(',')
        .filter(|r| !r.trim().is_empty())
        .filter_map(|r| {
            let Some((t, b)) = r.trim().rsplit_once(':') else {
                log::warn!("THESEUS_DIALOG_AUTO: {r:?} isn't <template>:<button>; skipped");
                return None;
            };
            let (t, b) = (t.trim(), b.trim());
            let template = (t != "*").then(|| t.to_string());
            let id = match b.strip_prefix("0x").or_else(|| b.strip_prefix("0X")) {
                Some(hex) => u32::from_str_radix(hex, 16).ok(),
                None => b.parse::<u32>().ok(),
            };
            let button = match id {
                Some(id) => Button::Id(id),
                None => Button::Text(b.to_string()),
            };
            Some(Rule { template, button })
        })
        .collect()
}

/// A button's text as compared: without '&' mnemonics, case folded.
fn plain(s: &str) -> String {
    s.replace('&', "").trim().to_lowercase()
}

/// The control a rule clicks in `dlg`: (its id, its window), if the rule is for `name`.
fn rule_target(ctx: &mut Context, rule: &Rule, name: &str, dlg: u32) -> Option<(u32, u32)> {
    if rule
        .template
        .as_deref()
        .is_some_and(|t| !t.eq_ignore_ascii_case(name))
    {
        return None;
    }
    match &rule.button {
        Button::Id(id) => {
            let h = super::GetDlgItem(ctx, HWND::from_raw(dlg), *id as i32).to_raw();
            (h != 0).then_some((*id, h))
        }
        Button::Text(text) => super::wnd::children(dlg).into_iter().find_map(|h| {
            let t = {
                let st = super::lock();
                String::from_utf16_lossy(st.windows.texts.get(&h)?)
            };
            let id = super::wnd::with_window(HWND::from_raw(h), |w| w.id)?;
            (plain(&t) == plain(text)).then_some((id, h))
        }),
    }
}

/// The top-level window a modal dialog's owner stands for (Wine: DIALOG_CreateIndirect walks
/// up from a WS_CHILD owner to its first parent that isn't one).
fn modal_owner(owner: u32) -> u32 {
    let mut owner = owner;
    for _ in 0..64 {
        let Some((style, parent)) =
            super::wnd::with_window(HWND::from_raw(owner), |w| (w.style, w.parent))
        else {
            break;
        };
        if style & (WS_POPUP | WS_CHILD) != WS_CHILD || parent == 0 {
            break;
        }
        owner = parent;
    }
    owner
}

/// Fails an auto-answered run fast: logged and reported fatal.
fn fail(name: &str, why: &str) {
    log::error!("dialog|{name}: {why}");
    crate::crash::report_fatal(&format!("dialog {name}"), why);
}

/// DialogBoxIndirectParam with the template at `template_at` (`name`: how it was named, for the
/// log and THESEUS_DIALOG_AUTO): the modal loop, then EndDialog's result; -1 when the dialog
/// can't be made or fails (see the module comment).
// Wine: dlls/user32/dialog.c DialogBoxIndirectParamAorW, DIALOG_DoDialogBox
// (The u32 name is what hidden code calls.)
#[allow(clippy::too_many_arguments, dead_code)]
pub(crate) fn run(
    ctx: &mut Context,
    rules: &[Rule],
    strict: bool,
    name: &str,
    hinstance: u32,
    template_at: u32,
    owner: u32,
    dlgproc: u32,
    param: u32,
    wide: bool,
) -> i32 {
    run_wide(
        ctx,
        rules,
        strict,
        name,
        hinstance,
        template_at,
        owner,
        dlgproc,
        param.into(),
        wide,
    ) as i32
}

/// run with a 64-bit program's whole dwInitParam and result (rows: dialogbox.*,
/// testdata/user32_64_values.w64.wine.txt).
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_wide(
    ctx: &mut Context,
    rules: &[Rule],
    strict: bool,
    name: &str,
    hinstance: u32,
    template_at: u32,
    owner: u32,
    dlgproc: u32,
    param: u64,
    wide: bool,
) -> i64 {
    let owner = modal_owner(owner);
    if super::dialog_canvas::wanted() {
        super::dialog_canvas::ensure_canvas();
    }
    let disabled = owner != 0 && super::wnd::is_window(owner) && {
        let o = HWND::from_raw(owner);
        super::IsWindowEnabled(ctx, o) && {
            super::EnableWindow(ctx, o, false);
            true
        }
    };
    let dlg = super::dialog_create::create_indirect_wide(
        ctx,
        hinstance,
        template_at,
        owner,
        dlgproc,
        param,
        wide,
    )
    .to_raw();
    let result = if dlg == 0 {
        -1
    } else {
        modal_loop(ctx, rules, strict, name, dlg, owner, wide)
    };
    if dlg != 0 && super::wnd::is_window(dlg) {
        super::DestroyWindow(ctx, HWND::from_raw(dlg));
    }
    if disabled {
        super::EnableWindow(ctx, HWND::from_raw(owner), true);
    }
    result
}

/// The loop (Wine: DIALOG_DoDialogBox): EndDialog's result; 0 when the dialog is destroyed
/// meanwhile; on WM_QUIT the dialog's result as it stands, the quit posted again; -1 when it
/// fails fast (see the module comment).
fn modal_loop(
    ctx: &mut Context,
    rules: &[Rule],
    strict: bool,
    name: &str,
    dlg: u32,
    owner: u32,
    wide: bool,
) -> i64 {
    // (EndDialog from WM_INITDIALOG: no loop, never shown.)
    if let Some(r) = super::dialog::ended_result(dlg) {
        return r;
    }
    let msg_size = super::layout::msg_size(ctx);
    let msg_at = crate::kernel32::lock()
        .process_heap
        .alloc(&mut ctx.memory, msg_size);
    if msg_at == 0 {
        return -1;
    }
    // (Ptr isn't Copy: one per use.)
    let msg = || Ptr::<super::MSG>::new(msg_at);
    let h = HWND::from_raw(dlg);
    let mut shown = false;
    let mut clicked: Option<u64> = None;
    let mut unanswered: Option<u64> = None;
    // (WM_ENTERIDLE once each time the queue goes empty: Wine sends it, then waits in
    // GetMessage; here the wait is a poll.)
    let mut idle_sent = false;
    let canvas = super::dialog_canvas::wanted();
    // When the loop began: in strict mode, or with THESEUS_DIALOG_AUTO's rules, a dialog whose
    // queue never goes empty and that gets no WM_TIMER (an owner whose WM_PAINT never validates
    // keeps one coming) is shown anyway after the deadline, so the deadlines below apply to it:
    // never a silent wait.
    let begun = crate::idle::clock_ns();
    let force_show = strict || !rules.is_empty();
    // A dialog already visible (a WS_VISIBLE template, or shown by its procedure or a hook
    // before the loop: MessageBox's) is drawn and answered at once; DIALOG_DoDialogBox's
    // ShowWindow would change nothing for it.
    if super::IsWindowVisible(ctx, h) {
        shown = true;
        (clicked, unanswered) = show(ctx, rules, strict, name, dlg, canvas);
    }
    let result = loop {
        if !super::wnd::is_window(dlg) {
            break 0;
        }
        if let Some(r) = super::dialog::ended_result(dlg) {
            break r;
        }
        let late = |t: &u64| crate::idle::clock_ns().saturating_sub(*t) > deadline_ns();
        if !shown && force_show && late(&begun) {
            log::warn!("dialog|{name}: its queue never went empty; shown anyway (faked)");
            crate::faked::faked!(
                "user32",
                "modal dialog (strict or THESEUS_DIALOG_AUTO): its queue never went empty and no WM_TIMER came, so it is shown after AUTO_END_WITHIN_NS (Windows would leave it hidden)"
            );
            shown = true;
            (clicked, unanswered) = show(ctx, rules, strict, name, dlg, canvas);
            continue;
        }
        if clicked.as_ref().is_some_and(late) {
            fail(name, "it didn't end after its auto-answer click");
            break -1;
        }
        if unanswered.as_ref().is_some_and(late) {
            fail(
                name,
                "no THESEUS_DIALOG_AUTO rule answers it, and it didn't end by itself",
            );
            break -1;
        }
        let got = if wide {
            super::PeekMessageW(ctx, msg(), HWND::null(), 0, 0, PM_REMOVE)
        } else {
            super::PeekMessageA(ctx, msg(), HWND::null(), 0, 0, PM_REMOVE)
        };
        if !got {
            // Wine: "ShowWindow the first time the queue goes empty".
            if !shown {
                shown = true;
                (clicked, unanswered) = show(ctx, rules, strict, name, dlg, canvas);
                continue;
            }
            if canvas {
                super::dialog_canvas::paint_if_dirty(ctx);
            }
            if !idle_sent {
                idle_sent = true;
                let style = super::wnd::with_window(h, |w| w.style).unwrap_or(0);
                if owner != 0 && style & DS_NOIDLEMSG == 0 {
                    super::wnd::send_message(ctx, owner, WM_ENTERIDLE, MSGF_DIALOGBOX, dlg);
                }
                continue; // (WM_ENTERIDLE's handler may have posted something)
            }
            crate::gil::sleep(10);
            continue;
        }
        idle_sent = false;
        let Some(mut m) = super::layout::read_msg(ctx, msg_at).map(|m| m.low()) else {
            break -1;
        };
        if canvas && shown {
            // (The host's input re-addressed to the dialog drawn in the canvas.)
            match super::dialog_canvas::route(ctx, dlg, &m) {
                super::dialog_canvas::Route::Keep => {}
                super::dialog_canvas::Route::Drop => continue,
                super::dialog_canvas::Route::Retarget(to) => {
                    let _ = super::layout::write_msg(ctx, msg_at, to);
                    m = to;
                }
            }
            // (Whatever the message does may change what the dialog shows, or the program
            // may present its own pixels over it.)
            super::dialog_canvas::dirty();
        }
        if m.message == WM_QUIT {
            // (Wine: the quit message is posted again for the program's own loop; the result
            // is the dialog's as it stands, its default id when EndDialog wasn't called.)
            super::PostQuitMessage(ctx, m.wParam as i32);
            if !super::wnd::is_window(dlg) {
                break 0;
            }
            break super::dialog::result_as_it_stands(dlg).unwrap_or(0);
        }
        if super::dialog::ended(dlg).is_none() && !super::IsDialogMessageA(ctx, h, msg()) {
            super::TranslateMessage(ctx, msg());
            if wide {
                super::DispatchMessageW(ctx, msg());
            } else {
                super::DispatchMessageA(ctx, msg());
            }
        }
        // Wine: a WM_TIMER dispatched before the queue first went empty shows the dialog too
        // (dialog.c's test_timer_message: the first timer sees it hidden, what it posts sees
        // it shown).
        if !shown
            && m.message == WM_TIMER
            && super::wnd::is_window(dlg)
            && super::dialog::ended(dlg).is_none()
        {
            shown = true;
            (clicked, unanswered) = show(ctx, rules, strict, name, dlg, canvas);
        }
    };
    crate::kernel32::lock()
        .process_heap
        .free(&mut ctx.memory, msg_at);
    if canvas && shown {
        super::dialog_canvas::end(ctx, dlg);
    }
    result
}

/// Shows the dialog (Wine: DIALOG_DoDialogBox's ShowWindow, the first time its queue goes empty
/// or after its first WM_TIMER), draws it in the canvas when that's wanted, and applies
/// THESEUS_DIALOG_AUTO's rules: (when a rule's click was posted, when strict mode's wait for an
/// unanswered dialog to end began).
fn show(
    ctx: &mut Context,
    rules: &[Rule],
    strict: bool,
    name: &str,
    dlg: u32,
    canvas: bool,
) -> (Option<u64>, Option<u64>) {
    let h = HWND::from_raw(dlg);
    if !super::IsWindowVisible(ctx, h) {
        super::ShowWindow(ctx, h, SW_SHOWNORMAL);
    }
    // (Under THE SWITCH's real mode the dialog is drawn in the canvas: dialog_canvas.)
    if canvas {
        super::dialog_canvas::begin(ctx, dlg);
    }
    let target = rules.iter().find_map(|r| rule_target(ctx, r, name, dlg));
    match target {
        Some((id, button)) => {
            log::warn!(
                "dialog|{name}: auto-answered (THESEUS_DIALOG_AUTO): control {id:#x} clicked"
            );
            crate::faked::hit_dyn("dialog-auto", "user32", name);
            super::PostMessageW(ctx, h, WM_COMMAND, id & 0xffff, button); // BN_CLICKED = 0
            (Some(crate::idle::clock_ns()), None)
        }
        None if strict => (None, Some(crate::idle::clock_ns())),
        None => {
            log::warn!("dialog|{name}: shown, waiting for the user");
            (None, None)
        }
    }
}
