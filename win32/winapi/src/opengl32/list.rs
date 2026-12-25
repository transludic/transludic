//! The GL 1.x front's command rules: the error flag (glGetError), what may run between glBegin
//! and glEnd, and display lists. GL 1.1 spec 2.5 (errors), 2.6.3 (commands within Begin/End),
//! 5.4 (display lists); Mesa: main/errors.c _mesa_error, main/dlist.c (save_* compile a command,
//! _mesa_CallList executes it with the execute table, so commands a list runs aren't compiled
//! again).
//!
//! An entry point of the front calls, in this order:
//! - `save(..)` if GL compiles it into a list: in GL_COMPILE mode the command is only recorded
//!   (no error is generated until the list runs);
//! - `outside_begin_end()` unless 2.6.3 allows it between glBegin and glEnd;
//! - then does its work, reporting errors with `error(..)`.

use crate::Context;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

pub const GL_NO_ERROR: u32 = 0;
pub const GL_INVALID_ENUM: u32 = 0x0500;
pub const GL_INVALID_VALUE: u32 = 0x0501;
pub const GL_INVALID_OPERATION: u32 = 0x0502;
pub const GL_STACK_OVERFLOW: u32 = 0x0503;
pub const GL_STACK_UNDERFLOW: u32 = 0x0504;

const GL_COMPILE: u32 = 0x1300;
const GL_COMPILE_AND_EXECUTE: u32 = 0x1301;
/// GL_MAX_LIST_NESTING: at least 64 (GL 1.1 spec table 6.27); Mesa's MAX_LIST_NESTING.
pub const MAX_LIST_NESTING: u32 = 64;

type Command = Rc<dyn Fn(&mut Context)>;

#[derive(Default)]
struct State {
    /// The error flag: the first error since glGetError last read it (GL 1.1 spec 2.5).
    error: u32,
    /// Between an executed glBegin and its glEnd.
    inside: bool,
    /// Every list name in use (glGenLists reserves names with empty lists), with its commands.
    lists: HashMap<u32, Rc<Vec<Command>>>,
    /// glNewList's name and mode, and the commands so far.
    compiling: Option<(u32, u32, Vec<Command>)>,
    /// glListBase.
    base: u32,
    /// How deep glCallList's execution is: commands run from a list aren't compiled again.
    depth: u32,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    STATE.with_borrow_mut(f)
}

/// A new context: no error, no lists.
pub fn reset() {
    with(|s| *s = State::default());
}

/// A share group's display lists (wglShareLists shares them; contexts.rs).
pub type Lists = HashMap<u32, Rc<Vec<Command>>>;

/// A context's own list state (contexts.rs keeps it while another context is current): the
/// error flag, glBegin/glEnd, an open glNewList, glListBase and glCallList's depth.
#[derive(Default)]
pub struct ListContext {
    error: u32,
    inside: bool,
    compiling: Option<(u32, u32, Vec<Command>)>,
    base: u32,
    depth: u32,
}

/// Exchange the current context's list state with `o`'s.
pub fn swap_context(o: &mut ListContext) {
    with(|s| {
        std::mem::swap(&mut s.error, &mut o.error);
        std::mem::swap(&mut s.inside, &mut o.inside);
        std::mem::swap(&mut s.compiling, &mut o.compiling);
        std::mem::swap(&mut s.base, &mut o.base);
        std::mem::swap(&mut s.depth, &mut o.depth);
    });
}

/// Exchange the current share group's lists with `o`.
pub fn swap_lists(o: &mut Lists) {
    with(|s| std::mem::swap(&mut s.lists, o));
}

/// Record `e` unless an error is already pending (GL 1.1 spec 2.5: the flag keeps the first).
pub fn error(e: u32) {
    with(|s| {
        if s.error == GL_NO_ERROR {
            s.error = e;
        }
    });
}

/// glGetError: the pending error, cleared. Between glBegin and glEnd it is itself an error
/// (2.6.3) and returns 0 (Mesa: main/errors.c _mesa_GetError,
/// ASSERT_OUTSIDE_BEGIN_END_WITH_RETVAL).
pub fn get_error() -> u32 {
    if !outside_begin_end() {
        return 0;
    }
    take_error()
}

/// Take and clear the pending list error without re-checking Begin/End.
pub fn take_error() -> u32 {
    with(|s| std::mem::take(&mut s.error))
}

/// False, with GL_INVALID_OPERATION, between glBegin and glEnd: for every command 2.6.3 doesn't
/// allow there. When a WGL context was created and then released (none current), GL commands
/// are silent no-ops without mutating the last context's error flag (Wine: dlls/opengl32/wgl.c).
pub fn outside_begin_end() -> bool {
    if !super::contexts::check_current() {
        return false;
    }
    let inside = with(|s| s.inside);
    if inside {
        error(GL_INVALID_OPERATION);
    }
    !inside
}

/// glBegin's and glEnd's part: whether the command may run (a glBegin inside, a glEnd outside,
/// are GL_INVALID_OPERATION), and the new state.
pub fn begin(on: bool) -> bool {
    let ok = with(|s| {
        let ok = s.inside != on;
        if ok {
            s.inside = on;
        }
        ok
    });
    if !ok {
        error(GL_INVALID_OPERATION);
    }
    ok
}

/// Whether a glBegin is open (for commands that act differently there).
pub fn inside() -> bool {
    with(|s| s.inside)
}

/// Whether a command now would be compiled (a list is open and no glCallList is running): for
/// commands that copy their pointer arguments only then.
pub fn compiling() -> bool {
    with(|s| s.depth == 0 && s.compiling.is_some())
}

/// Compile `f` into the list being made, if any. Returns true when the command must not run
/// now (GL_COMPILE); false to run it (no list, GL_COMPILE_AND_EXECUTE, or the command is run by
/// glCallList).
pub fn save(f: impl Fn(&mut Context) + 'static) -> bool {
    with(|s| {
        if s.depth > 0 {
            return false;
        }
        match &mut s.compiling {
            Some((_, mode, cmds)) => {
                cmds.push(Rc::new(f));
                *mode == GL_COMPILE
            }
            None => false,
        }
    })
}

/// glNewList (5.4): name 0 is GL_INVALID_VALUE, a mode other than GL_COMPILE and
/// GL_COMPILE_AND_EXECUTE GL_INVALID_ENUM, a glNewList while one is open GL_INVALID_OPERATION.
pub fn new_list(name: u32, mode: u32) {
    if !outside_begin_end() {
        return;
    }
    if name == 0 {
        return error(GL_INVALID_VALUE);
    }
    if mode != GL_COMPILE && mode != GL_COMPILE_AND_EXECUTE {
        return error(GL_INVALID_ENUM);
    }
    let open = with(|s| {
        let open = s.compiling.is_some();
        if !open {
            s.compiling = Some((name, mode, Vec::new()));
        }
        open
    });
    if open {
        error(GL_INVALID_OPERATION);
    }
}

/// glEndList (5.4): without an open glNewList, GL_INVALID_OPERATION. The list replaces any
/// old one of that name only now.
pub fn end_list() {
    if !outside_begin_end() {
        return;
    }
    let done = with(|s| {
        let (name, _, cmds) = s.compiling.take()?;
        s.lists.insert(name, Rc::new(cmds));
        Some(())
    });
    if done.is_some() {
        super::contexts::touch();
    }
    if done.is_none() {
        error(GL_INVALID_OPERATION);
    }
}

/// Run list `name` (5.4): an undefined name does nothing; past GL_MAX_LIST_NESTING levels a
/// call does nothing (Mesa: execute_list's MAX_LIST_NESTING check).
pub fn call_list(ctx: &mut Context, name: u32) {
    let Some(cmds) = with(|s| {
        if s.depth >= MAX_LIST_NESTING {
            return None;
        }
        let l = s.lists.get(&name).cloned()?;
        s.depth = s.depth.saturating_add(1);
        Some(l)
    }) else {
        return;
    };
    for c in cmds.iter() {
        c(ctx);
    }
    with(|s| s.depth = s.depth.saturating_sub(1));
}

/// glListBase's value (added to glCallLists' names).
pub fn base() -> u32 {
    with(|s| s.base)
}

pub fn set_base(b: u32) {
    with(|s| s.base = b);
}

/// glGenLists (5.4): `range` unused names in a row, reserved (glIsList is true for them), the
/// first returned; 0 for a range of 0; GL_INVALID_VALUE for a negative one.
pub fn gen_lists(range: i32) -> u32 {
    if !outside_begin_end() {
        return 0;
    }
    if range < 0 {
        error(GL_INVALID_VALUE);
        return 0;
    }
    if range == 0 {
        return 0;
    }
    with(|s| {
        let mut first = 1u32;
        loop {
            let Some(end) = first.checked_add(range as u32) else {
                return 0;
            };
            match (first..end).find(|n| s.lists.contains_key(n)) {
                Some(used) => first = used.saturating_add(1),
                None => {
                    for n in first..end {
                        s.lists.insert(n, Rc::new(Vec::new()));
                    }
                    super::contexts::touch();
                    return first;
                }
            }
        }
    })
}

/// glDeleteLists (5.4): names `list` to `list + range - 1`; unused ones are ignored; a negative
/// range is GL_INVALID_VALUE.
pub fn delete_lists(list: u32, range: i32) {
    if !outside_begin_end() {
        return;
    }
    if range < 0 {
        return error(GL_INVALID_VALUE);
    }
    with(|s| {
        for i in 0..range as u32 {
            s.lists.remove(&list.wrapping_add(i));
        }
    });
    super::contexts::touch();
}

/// The number of commands in list `name` (tests: what a command records).
#[cfg(test)]
pub fn len(name: u32) -> Option<usize> {
    with(|s| s.lists.get(&name).map(|l| l.len()))
}

/// glIsList (5.4): whether the name is in use.
pub fn is_list(name: u32) -> bool {
    if !outside_begin_end() {
        return false;
    }
    with(|s| s.lists.contains_key(&name))
}

/// glGet of the list state (GL 1.1 spec table 6.27): GL_LIST_MODE, GL_MAX_LIST_NESTING,
/// GL_LIST_BASE, GL_LIST_INDEX.
pub fn get(pname: u32) -> Option<Vec<f64>> {
    with(|s| {
        Some(vec![match pname {
            0x0b30 => s.compiling.as_ref().map_or(0, |c| c.1) as f64,
            0x0b31 => MAX_LIST_NESTING as f64,
            0x0b32 => s.base as f64,
            0x0b33 => s.compiling.as_ref().map_or(0, |c| c.0) as f64,
            _ => return None,
        }])
    })
}
