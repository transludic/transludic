//! Thread inputs: the key state and cursor show count each thread with a message queue has (or
//! shares with the threads AttachThreadInput joined to it), for threads other than the main one.
//! The main thread's input is the one the program's windows and the host's input use: its key
//! state is Input::msg_keys and its show count Mouse::show_count; a thread joined to it uses
//! those.
//!
//! Wine: server/queue.c. A thread input is made with every key up and the desktop's state as
//! last synced (create_thread_input). GetKeyState first syncs it (get_key_state,
//! sync_input_keystate: each key whose desktop byte changed since the last sync takes the
//! desktop's byte); GetKeyboardState reads it as it is (win32u NtUserGetKeyboardState reads the
//! shared memory, no request; a thread with no queue gets all zeroes); SetKeyboardState replaces
//! it and takes the desktop's state as synced (set_key_state). An input is only locked against
//! syncing while key or mouse-button messages wait in a queue of it, which never happens to
//! these inputs: the host's input goes to the main thread's queue. Each queue keeps its own
//! ShowCursor count and the input's count is its queues' sum (set_cursor, assign_thread_input,
//! cleanup_msg_queue). Joining moves every queue of both inputs to one (attach_thread_input) and
//! clears that input's key state (assign_thread_input); parting gives the thread a new input
//! (detach_thread_input).
// provenance: wine-informed server/queue.c create_thread_input, sync_input_keystate, get_key_state, set_key_state, set_cursor, attach_thread_input, detach_thread_input, assign_thread_input (LGPL-2.1-or-later)

use std::collections::HashMap;

/// The id of the main thread's input (Input::msg_keys, Mouse::show_count).
const MAIN_INPUT: u32 = 0;

/// One input other than the main thread's.
#[derive(Clone)]
struct InputState {
    keys: [u8; 256],
    /// The desktop's state as of the last sync (Wine: thread_input desktop_keystate).
    synced: [u8; 256],
    /// The sum of its queues' ShowCursor counts.
    cursor_count: i32,
}

impl InputState {
    fn new(desktop: &[u8; 256]) -> Self {
        InputState {
            keys: [0; 256],
            synced: *desktop,
            cursor_count: 0,
        }
    }
}

/// A queue of a thread other than the main one.
#[derive(Clone, Copy)]
struct Queue {
    input: u32,
    /// This queue's ShowCursor count (Wine: msg_queue cursor_count).
    cursor_count: i32,
}

/// The main thread's input, which lives in Input (see the module doc).
pub struct MainInput<'a> {
    pub keys: &'a mut [u8; 256],
    pub cursor_count: &'a mut i32,
}

#[derive(Default)]
pub struct ThreadInputs {
    /// By thread id: the threads (not the main one) that have a queue.
    queues: HashMap<u32, Queue>,
    /// By input id (never MAIN_INPUT).
    inputs: HashMap<u32, InputState>,
    /// The main thread's queue's own ShowCursor count (the main input's sum is Mouse::show_count).
    main_cursor_count: i32,
    /// AttachThreadInput's joins as (from, to), for parting them again.
    attachments: Vec<(u32, u32)>,
    next_input: u32,
}

/// Why AttachThreadInput failed, as its last error.
#[derive(Debug, PartialEq, Eq)]
pub enum AttachError {
    /// ERROR_INVALID_PARAMETER: a thread with no queue (as we track queues: Wine makes one in
    /// more calls, e.g. SendMessage, SetCursor, SetFocus, SetCapture, MsgWaitForMultipleObjects).
    NoQueue,
    /// ERROR_INVALID_PARAMETER: parting threads that weren't joined.
    InvalidParameter,
    /// ERROR_ACCESS_DENIED: a thread joined to itself.
    AccessDenied,
}

impl ThreadInputs {
    /// Thread `thread` (not the main one) has a queue from now on: made with an input of its
    /// own if it is new.
    pub fn make_queue(&mut self, thread: u32, desktop: &[u8; 256]) {
        if self.queues.contains_key(&thread) {
            return;
        }
        let input = self.new_input(desktop);
        self.queues.insert(
            thread,
            Queue {
                input,
                cursor_count: 0,
            },
        );
    }

    fn new_input(&mut self, desktop: &[u8; 256]) -> u32 {
        self.next_input = self.next_input.wrapping_add(1).max(1);
        while self.inputs.contains_key(&self.next_input) {
            self.next_input = self.next_input.wrapping_add(1).max(1);
        }
        self.inputs
            .insert(self.next_input, InputState::new(desktop));
        self.next_input
    }

    /// The input of thread `thread` (not the main one), if it has a queue.
    fn input_of(&self, thread: u32) -> Option<u32> {
        self.queues.get(&thread).map(|q| q.input)
    }

    /// GetKeyState on thread `thread` (not the main one): its input's state of `vkey`, synced
    /// with the desktop's first (an input joined to the main thread's is the main one's, as
    /// the main thread sees it). Makes the thread's queue.
    pub fn key_state(
        &mut self,
        thread: u32,
        vkey: u8,
        desktop: &[u8; 256],
        main: &[u8; 256],
    ) -> u8 {
        self.make_queue(thread, desktop);
        let Some(input) = self.input_of(thread).and_then(|i| self.inputs.get_mut(&i)) else {
            return main.get(usize::from(vkey)).copied().unwrap_or(0);
        };
        for ((key, synced), now) in input
            .keys
            .iter_mut()
            .zip(input.synced.iter_mut())
            .zip(desktop.iter())
        {
            if synced != now {
                *key = *now;
                *synced = *now;
            }
        }
        input.keys.get(usize::from(vkey)).copied().unwrap_or(0)
    }

    /// GetKeyboardState on thread `thread` (not the main one): its input's state unsynced; all
    /// up for a thread with no queue.
    pub fn keys(&self, thread: u32, main: &[u8; 256]) -> [u8; 256] {
        match self.input_of(thread) {
            None => [0; 256],
            Some(MAIN_INPUT) => *main,
            Some(i) => self.inputs.get(&i).map_or([0; 256], |s| s.keys),
        }
    }

    /// SetKeyboardState on thread `thread` (not the main one): its input's state replaced and
    /// the desktop's taken as synced. Makes the thread's queue.
    pub fn set_keys(&mut self, thread: u32, keys: [u8; 256], desktop: &[u8; 256], main: MainInput) {
        self.make_queue(thread, desktop);
        match self.input_of(thread).and_then(|i| self.inputs.get_mut(&i)) {
            Some(input) => {
                input.keys = keys;
                input.synced = *desktop;
            }
            None => *main.keys = keys,
        }
    }

    /// ShowCursor on thread `thread` (the main one included): its queue's count and its input's
    /// move by `delta`; the input's new count. Makes the thread's queue.
    pub fn show_cursor(
        &mut self,
        thread: u32,
        is_main: bool,
        delta: i32,
        desktop: &[u8; 256],
        main: MainInput,
    ) -> i32 {
        let input = if is_main {
            self.main_cursor_count = self.main_cursor_count.wrapping_add(delta);
            MAIN_INPUT
        } else {
            self.make_queue(thread, desktop);
            let Some(queue) = self.queues.get_mut(&thread) else {
                return 0;
            };
            queue.cursor_count = queue.cursor_count.wrapping_add(delta);
            queue.input
        };
        match self.inputs.get_mut(&input) {
            Some(input) => {
                input.cursor_count = input.cursor_count.wrapping_add(delta);
                input.cursor_count
            }
            None => {
                *main.cursor_count = main.cursor_count.wrapping_add(delta);
                *main.cursor_count
            }
        }
    }

    /// Moves every queue of inputs `from` and `to` to input `to`, whose key state is cleared
    /// (Wine: attach_thread_input, assign_thread_input; nothing changes when they're one).
    fn join(&mut self, from: u32, to: u32, main: &mut MainInput) {
        if from == to {
            return;
        }
        let moved = self.inputs.remove(&from).map_or(0, |s| s.cursor_count);
        let moved = if from == MAIN_INPUT {
            let count = *main.cursor_count;
            *main.cursor_count = 0;
            count
        } else {
            moved
        };
        for queue in self.queues.values_mut() {
            if queue.input == from {
                queue.input = to;
            }
        }
        match self.inputs.get_mut(&to) {
            Some(input) => {
                input.cursor_count = input.cursor_count.wrapping_add(moved);
                input.keys = [0; 256];
            }
            None => {
                *main.cursor_count = main.cursor_count.wrapping_add(moved);
                *main.keys = [0; 256];
            }
        }
    }

    /// AttachThreadInput(from, to, attach) between threads that exist; `current` is the calling
    /// thread, which gets a queue if it is one of them. Wine: server/queue.c
    /// DECL_HANDLER(attach_thread_input): a thread with no queue is ERROR_INVALID_PARAMETER, a
    /// thread joined to itself ERROR_ACCESS_DENIED, and parting threads not joined
    /// ERROR_INVALID_PARAMETER (detach_thread_input).
    pub fn attach(
        &mut self,
        (from, to): (u32, u32),
        attach: bool,
        current: u32,
        main_thread: u32,
        desktop: &[u8; 256],
        mut main: MainInput,
    ) -> Result<(), AttachError> {
        for thread in [from, to] {
            if thread == current && thread != main_thread {
                self.make_queue(thread, desktop);
            }
        }
        let input = |s: &Self, t: u32| {
            if t == main_thread {
                Some(MAIN_INPUT)
            } else {
                s.input_of(t)
            }
        };
        let (Some(input_from), Some(input_to)) = (input(self, from), input(self, to)) else {
            return Err(AttachError::NoQueue);
        };
        if from == to {
            return Err(AttachError::AccessDenied);
        }
        if attach {
            self.attachments.push((from, to));
            // The main thread's input stays the main one (Wine would move the main thread to
            // the other's input: the same threads end up sharing one input either way).
            if input_from == MAIN_INPUT {
                self.join(input_to, MAIN_INPUT, &mut main);
            } else {
                self.join(input_from, input_to, &mut main);
            }
            return Ok(());
        }
        // Joins are counted, either order alike: one goes, and the threads part only with the
        // last (Wine: detach_thread_input; user32/tests/input.c "attachments are refcounted").
        let joined = |&(a, b): &(u32, u32)| (a == from || a == to) && (b == from || b == to);
        let Some(i) = self.attachments.iter().position(joined) else {
            return Err(AttachError::InvalidParameter);
        };
        self.attachments.remove(i);
        if self.attachments.iter().any(joined) {
            return Ok(());
        }
        // `from` leaves with an input of its own, taking its queue's count along (Wine:
        // detach_thread_input). For the main thread, the others leave instead, to an input
        // that keeps the main one's key state.
        let input = self.new_input(desktop);
        if from == main_thread {
            let main_count = self.main_cursor_count;
            let others = main.cursor_count.wrapping_sub(main_count);
            *main.cursor_count = main_count;
            for queue in self.queues.values_mut() {
                if queue.input == MAIN_INPUT {
                    queue.input = input;
                }
            }
            if let Some(state) = self.inputs.get_mut(&input) {
                state.keys = *main.keys;
                state.cursor_count = others;
            }
            *main.keys = [0; 256];
        } else if let Some(queue) = self.queues.get_mut(&from) {
            let count = queue.cursor_count;
            let old = std::mem::replace(&mut queue.input, input);
            match self.inputs.get_mut(&old) {
                Some(state) => state.cursor_count = state.cursor_count.wrapping_sub(count),
                None => *main.cursor_count = main.cursor_count.wrapping_sub(count),
            }
            if let Some(state) = self.inputs.get_mut(&input) {
                state.cursor_count = count;
            }
        }
        self.drop_unused_inputs();
        Ok(())
    }

    /// Inputs no queue uses any more go (Wine: a thread_input is freed with its last queue).
    fn drop_unused_inputs(&mut self) {
        let queues = &self.queues;
        self.inputs
            .retain(|id, _| queues.values().any(|q| q.input == *id));
    }

    /// Tests: how many inputs there are besides the main thread's.
    #[cfg(test)]
    pub fn input_count(&self) -> usize {
        self.inputs.len()
    }

    /// Thread `thread` (not the main one) ended: its queue's count leaves its input, which goes
    /// with its last queue (Wine: cleanup_msg_queue).
    pub fn thread_exited(&mut self, thread: u32, main: MainInput) {
        self.attachments
            .retain(|&(a, b)| a != thread && b != thread);
        let Some(queue) = self.queues.remove(&thread) else {
            return;
        };
        match self.inputs.get_mut(&queue.input) {
            Some(input) => input.cursor_count = input.cursor_count.wrapping_sub(queue.cursor_count),
            None => *main.cursor_count = main.cursor_count.wrapping_sub(queue.cursor_count),
        }
        self.drop_unused_inputs();
    }
}
