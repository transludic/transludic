// provenance-file: wine-informed dlls/kernelbase/process.c; dlls/kernelbase/console.c
//! A child process's inherited console. On Windows a console program (IMAGE_SUBSYSTEM_WINDOWS_CUI)
//! started without CREATE_NEW_CONSOLE, DETACHED_PROCESS or CREATE_NO_WINDOW attaches to its
//! parent's console (Wine: kernelbase/process.c create_process_params, ConsoleHandle = the
//! parent's; ntdll/unix/env.c create_startup_info, passed to a CUI image only; kernelbase/console.c
//! init_console: create_console_connection); a GUI program never gets one. A child here is another
//! host process (child.rs), and the parent's console lives in its memory (console.rs), so the
//! child gets a copy of it: CreateProcess passes the console's state (cursor, attributes, window,
//! modes, code pages, title) in THESEUS_CONSOLE, and a CUI child starts with a console made from
//! it, before the program runs. CREATE_NEW_CONSOLE, CREATE_NO_WINDOW and a parent without a
//! console pass "new" instead.
//!
//! Divergences (faked!, kind "differs"): a copy, not the same console. The cells aren't copied,
//! and what either process changes (modes, code pages, cursor, text) the other doesn't see. A CUI
//! child given "new" starts without a console (Windows: one of its own). A title past TITLE_MAX
//! bytes reaches the child cut. An inherited console's WriteConsole text goes to the host's
//! stdout (console_echo.rs).

use runtime::Context;

/// The environment variable that carries the parent's console to the child.
pub(super) const VAR: &str = "THESEUS_CONSOLE";

/// VAR's value for a child that gets a console of its own (CREATE_NEW_CONSOLE, CREATE_NO_WINDOW).
pub(super) const NEW: &str = "new";

/// winbase.h creation flags that give a child no console of its parent's.
const DETACHED_PROCESS: u32 = 0x8;
const CREATE_NEW_CONSOLE: u32 = 0x10;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// winnt.h IMAGE_SUBSYSTEM_WINDOWS_CUI: a console program (the only kind that gets a console).
const IMAGE_SUBSYSTEM_WINDOWS_CUI: u16 = 3;

/// The most bytes of the console's title a child gets. Its hex in VAR is twice as long, and Linux
/// takes one environment string of at most MAX_ARG_STRLEN (128 KiB, with the name): a longer
/// one fails the spawn (E2BIG). Windows keeps a console title under 64 KiB of UTF-16 (32767
/// characters: SetConsoleTitle docs); Wine's conhost stores any length.
pub(super) const TITLE_MAX: usize = 0x7fff;

/// What CreateProcess with `flags` passes to the child in VAR: NEW for a console of its own,
/// this process's console for one that attaches to it, nothing (None) for none. (The child
/// decides by its own subsystem whether it takes one: seed_inherited_console.)
// Wine: dlls/kernelbase/process.c create_process_params (CREATE_NEW_CONSOLE: a new console;
// else DETACHED_PROCESS: none; else CREATE_NO_WINDOW: a new one without a window; else the
// parent's, or a new one when the parent has none: CONSOLE_HANDLE_ALLOC)
pub(super) fn for_child(flags: u32) -> Option<String> {
    if flags & CREATE_NEW_CONSOLE != 0 {
        return Some(NEW.to_string());
    }
    if flags & DETACHED_PROCESS != 0 {
        return None;
    }
    if flags & CREATE_NO_WINDOW != 0 {
        return Some(NEW.to_string());
    }
    let Some((v, cut)) = super::console::with_main(|c| {
        let title: String = c
            .title
            .iter()
            .take(TITLE_MAX)
            .map(|b| format!("{b:02x}"))
            .collect();
        let v = format!(
            "1 {} {} {} {} {} {} {} {} {} {} {} {} {} {}",
            c.cursor.0,
            c.cursor.1,
            c.attr,
            c.win[0],
            c.win[1],
            c.win[2],
            c.win[3],
            c.mode,
            c.input_mode,
            c.input_cp,
            c.output_cp,
            c.cursor_size,
            u8::from(c.cursor_visible),
            if title.is_empty() { "-" } else { &title },
        );
        (v, c.title.len() > TITLE_MAX)
    }) else {
        return Some(NEW.to_string());
    };
    if cut {
        crate::faked::faked!(
            kind: "differs",
            "kernel32",
            "inherited console: a title over 32767 bytes reaches the child cut to its first 32767 (an environment string is at most 128 KiB)"
        );
    }
    Some(v)
}

/// The PEB's ProcessParameters->ConsoleHandle: `h`, the console's (its input event's handle: a
/// handle no other object has, never NULL), or NULL once it is freed. Programs only test it
/// against NULL (kernel32/tests/console.c 4585, 4643).
// Wine: dlls/kernelbase/console.c alloc_console (ConsoleHandle = the condrv handle), FreeConsole
// (ConsoleHandle = NULL)
pub(super) fn set_peb_console(ctx: &mut Context, h: u32) {
    match super::process::console_handle_addr(ctx) {
        Some(at) => ctx.memory.write::<u32>(at, h),
        None => crate::faked::faked!(
            kind: "differs",
            "kernel32",
            "AllocConsole/FreeConsole before the PEB's ProcessParameters exist (or in 64-bit code): ProcessParameters->ConsoleHandle isn't kept"
        ),
    }
}

/// The console state VAR's value describes (for_child's format), if it is one.
struct Inherited {
    cursor: (u32, u32),
    attr: u16,
    win: [i16; 4],
    mode: u32,
    input_mode: u32,
    input_cp: u32,
    output_cp: u32,
    cursor_size: u32,
    cursor_visible: bool,
    title: Vec<u8>,
}

fn parse(v: &str) -> Option<Inherited> {
    let f: Vec<&str> = v.split(' ').collect();
    if f.len() != 15 || f.first() != Some(&"1") {
        return None;
    }
    let n = |i: usize| -> Option<i64> { f.get(i)?.parse().ok() };
    let u = |i: usize| -> Option<u32> { u32::try_from(n(i)?).ok() };
    let s = |i: usize| -> Option<i16> { i16::try_from(n(i)?).ok() };
    let title_hex = *f.get(14)?;
    let title = if title_hex == "-" {
        Vec::new()
    } else {
        let b = title_hex.as_bytes();
        if b.len() & 1 != 0 {
            return None;
        }
        b.chunks(2)
            .map(|p| u8::from_str_radix(std::str::from_utf8(p).ok()?, 16).ok())
            .collect::<Option<Vec<u8>>>()?
    };
    let cursor = (u(1)?, u(2)?);
    if cursor.0 >= super::console::WIDTH || cursor.1 >= super::console::HEIGHT {
        return None;
    }
    Some(Inherited {
        cursor,
        attr: u16::try_from(n(3)?).ok()?,
        win: [s(4)?, s(5)?, s(6)?, s(7)?],
        mode: u(8)?,
        input_mode: u(9)?,
        input_cp: u(10)?,
        output_cp: u(11)?,
        cursor_size: u(12)?,
        cursor_visible: u(13)? != 0,
        title,
    })
}

/// At the start of a child process (before the program runs): the console its parent passed
/// in VAR, if any, when the program is a console one (a GUI program gets none, as on Windows).
/// NEW (a console of its own) and a malformed value leave it without one, as before.
// Wine: dlls/ntdll/unix/env.c create_startup_info (the parent's console handle passed only to an
// IMAGE_SUBSYSTEM_WINDOWS_CUI image); dlls/kernelbase/console.c init_console (CONSOLE_HANDLE_ALLOC:
// alloc_console only when the exe's OptionalHeader.Subsystem is IMAGE_SUBSYSTEM_WINDOWS_CUI)
pub fn seed_inherited_console(ctx: &mut Context) {
    // And the parent's STARTUPINFO (startinfo.rs), which needs the image's subsystem too.
    super::startinfo::seed_from_env(ctx);
    let Some(v) = host::env_var(VAR) else {
        return;
    };
    match own_subsystem(ctx) {
        Some(IMAGE_SUBSYSTEM_WINDOWS_CUI) => {}
        Some(_) => return,
        None => {
            crate::faked::faked!(
                kind: "differs",
                "kernel32",
                "inherited console: the exe's PE headers aren't in memory (its subsystem unknown): no console"
            );
            return;
        }
    }
    if v == NEW {
        crate::faked::faked!(
            kind: "differs",
            "kernel32",
            "CreateProcess CREATE_NEW_CONSOLE / CREATE_NO_WINDOW (or from a parent without a console): a console program starts without a console (Windows: a new one of its own)"
        );
        return;
    }
    seed(ctx, &v);
}

/// The exe's OptionalHeader.Subsystem, from its headers at the image base (None when they
/// aren't there).
// Wine: dlls/kernelbase/console.c init_console (RtlImageNtHeader( GetModuleHandleW( NULL )
// )->OptionalHeader.Subsystem)
pub(super) fn own_subsystem(ctx: &Context) -> Option<u16> {
    let base = super::image_base()?;
    let read32 = |at: u32| crate::Ptr::<u32>::new(at).read(&ctx.memory);
    if crate::Ptr::<u16>::new(base).read(&ctx.memory)? != 0x5a4d {
        return None; // "MZ"
    }
    let nt = base.checked_add(read32(base.checked_add(0x3c)?)?)?;
    if read32(nt)? != 0x4550 {
        return None; // "PE\0\0"
    }
    // Subsystem: 68 bytes into the optional header (PE32 and PE32+ alike), which follows the
    // signature (4 bytes) and the file header (20): 0x5c.
    crate::Ptr::<u16>::new(nt.checked_add(0x5c)?).read(&ctx.memory)
}

/// The console VAR's value `v` describes, made this process's console.
pub(super) fn seed(ctx: &mut Context, v: &str) -> bool {
    let Some(st) = parse(v) else {
        log::warn!("{VAR}={v:?}: not a console description; no console");
        return false;
    };
    if !super::AllocConsole(ctx) {
        return false;
    }
    crate::faked::faked!(
        kind: "differs",
        "kernel32",
        "inherited console: a child gets a copy of its parent's console (cursor, attributes, window, modes, code pages, title; not the cells); what either process changes the other doesn't see; its WriteConsole text goes to the host's stdout"
    );
    super::console::with_main(|c| {
        c.cursor = st.cursor;
        c.attr = st.attr;
        c.win = st.win;
        c.mode = st.mode;
        c.input_mode = st.input_mode;
        c.input_cp = st.input_cp;
        c.output_cp = st.output_cp;
        c.cursor_size = st.cursor_size;
        c.cursor_visible = st.cursor_visible;
        c.title = st.title;
    })
    .inspect(|_| super::console_echo::set_inherited(true))
    .is_some()
}
