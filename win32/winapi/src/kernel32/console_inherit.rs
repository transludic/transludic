// provenance-file: wine-informed dlls/kernelbase/process.c; dlls/kernelbase/console.c
//! A child process's inherited console. On Windows a child started without CREATE_NEW_CONSOLE,
//! DETACHED_PROCESS or CREATE_NO_WINDOW attaches to its parent's console (Wine:
//! kernelbase/process.c create_process_params, ConsoleHandle = the parent's; kernelbase/console.c
//! init_console: create_console_connection). A child here is another host process (child.rs),
//! and the parent's console lives in its memory (console.rs), so the child gets a copy of it:
//! CreateProcess passes the console's state (cursor, attributes, window, modes, code pages,
//! title) in THESEUS_CONSOLE, and the child starts with a console made from it, before the
//! program runs.
//!
//! Divergence (faked!): a copy, not the same console. The cells aren't copied, and what either
//! process changes (modes, code pages, cursor, text) the other doesn't see.

use runtime::Context;

/// The environment variable that carries the parent's console to the child.
pub(super) const VAR: &str = "THESEUS_CONSOLE";

/// winbase.h creation flags that give a child no console of its parent's.
const DETACHED_PROCESS: u32 = 0x8;
const CREATE_NEW_CONSOLE: u32 = 0x10;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// What CreateProcess with `flags` passes to the child in VAR: this process's console, if it has
/// one and the child attaches to it.
// Wine: dlls/kernelbase/process.c create_process_params (CREATE_NEW_CONSOLE: a new console;
// DETACHED_PROCESS: none; CREATE_NO_WINDOW: a new one without a window; else the parent's)
pub(super) fn for_child(flags: u32) -> Option<String> {
    if flags & (DETACHED_PROCESS | CREATE_NEW_CONSOLE | CREATE_NO_WINDOW) != 0 {
        if flags & (CREATE_NEW_CONSOLE | CREATE_NO_WINDOW) != 0 {
            crate::faked::faked!(
                "kernel32",
                "CreateProcess CREATE_NEW_CONSOLE / CREATE_NO_WINDOW: the child starts without a console (a console program gets none)"
            );
        }
        return None;
    }
    super::console::with_main(|c| {
        let title: String = c.title.iter().map(|b| format!("{b:02x}")).collect();
        format!(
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
        )
    })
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
/// in VAR, if any. A malformed value is logged and ignored (no console, as before).
pub fn seed_inherited_console(ctx: &mut Context) {
    let Some(v) = host::env_var(VAR) else {
        return;
    };
    seed(ctx, &v);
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
        "inherited console: a child gets a copy of its parent's console (cursor, attributes, window, modes, code pages, title; not the cells); what either process changes the other doesn't see"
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
    .is_some()
}
