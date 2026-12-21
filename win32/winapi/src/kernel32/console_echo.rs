// provenance-file: wine-informed programs/conhost/conhost.c
//! What WriteConsoleA / WriteConsoleW write to an inherited console's own screen buffer (its
//! standard output and error handles) also goes to the host's stdout, as WriteFile's on those
//! handles does (file.rs). A child here is another host process (child.rs) whose console is a
//! copy of its parent's (console_inherit.rs), and a console program's C runtime writes with
//! WriteConsoleW once GetConsoleMode on its standard output succeeds.
//!
//! Divergence, on purpose: in Wine the child would write into the parent's console itself,
//! wherever that shows; the only Wine console whose text goes to the program's stdout is a
//! conhost --unix, the one a program started from a terminal gets (conhost.c main: headless,
//! tty_output = stdout; write_console -> update_output -> tty_write). The parent's console here
//! is in another process's memory, so the child's text goes to the host's stdout instead, where
//! it went before children got a console (their C runtime then wrote with WriteFile). Marked
//! with console_inherit.rs's "a copy" faked! site.
//!
//! A console made by AllocConsole isn't echoed (its text stays in the buffer and the log): Wine's
//! AllocConsole starts a conhost with a window of its own (kernelbase/console.c alloc_console(
//! FALSE ), not --headless), which never writes to the program's stdout.

use std::sync::atomic::{AtomicBool, Ordering};

/// Whether this process's console is the one its parent passed: set by console_inherit.rs seed,
/// cleared by FreeConsole.
static INHERITED: AtomicBool = AtomicBool::new(false);

/// This process's console is (`on`) or is no longer the one its parent passed.
pub(super) fn set_inherited(on: bool) {
    INHERITED.store(on, Ordering::SeqCst);
}

/// `text`, just written to `h`, to the host's stdout if `h` is an inherited console's own screen
/// buffer (true then). The bytes as they are, as WriteFile's (file.rs).
// Wine: programs/conhost/conhost.c update_output (the screen buffer's text to the tty)
pub(super) fn echo(h: u32, text: &[u8]) -> bool {
    if !INHERITED.load(Ordering::SeqCst) || super::console::kind(h) != super::console::Kind::Output
    {
        return false;
    }
    host::host().console_write(text);
    true
}

/// WriteConsoleW's characters, just written to `h`, to the host's stdout as UTF-8 if `h` is an
/// inherited console's own screen buffer (true then).
// Wine: programs/conhost/conhost.c update_output (WideCharToMultiByte( get_tty_cp(): CP_UTF8 or
// the Unix code page ))
pub(super) fn echo_wide(h: u32, units: &[u16]) -> bool {
    echo(h, String::from_utf16_lossy(units).as_bytes())
}
