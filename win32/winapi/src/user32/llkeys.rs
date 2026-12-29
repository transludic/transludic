//! Keys on their way to the WH_KEYBOARD_LL hooks. The hook runs on the thread that installed it,
//! when that thread looks at its messages (Microsoft: "LowLevelKeyboardProc callback function"),
//! so while one is installed a key is held here before it changes the key state or posts a
//! message, and the input behind it waits its turn. A nonzero result of the hook swallows the
//! key. A key waits for `TIMEOUT_MS` at most, counted from when it is the next one for the hook:
//! past that it goes on, unseen if its thread has not looked, and also while the hook still has
//! it, whose result then counts for nothing.
//!
//! What is in a hook stays in the queue, marked, until then: nothing behind it goes on. It is
//! taken out when the hook returns, when the hook leaves by unwinding, when its thread ends, or
//! when its time runs out. A hook that runs a message loop is entered again for the keys behind.
//!
//! The held input is in user32's state (MessageQueue::held); what is read with that lock taken,
//! or while waiting, is in the atomics here, written by `publish` from the queue itself.

use std::{
    collections::VecDeque,
    sync::atomic::{AtomicBool, AtomicU32, Ordering},
};

use runtime::Context;

use super::{message::DinputNotify, rawinput::RawEvent};

const WH_KEYBOARD_LL: i32 = 13;
/// The longest a hook's thread is waited for (LowLevelKeyboardProc, LowLevelHooksTimeout: the
/// most Windows 10 version 1709 and later take is 1000 ms).
pub(super) const TIMEOUT_MS: u32 = 1000;

/// The thread that installed the newest WH_KEYBOARD_LL hook; 0 with none.
static OWNER: AtomicU32 = AtomicU32::new(0);
/// How much input is held, what is in a hook included.
static HELD: AtomicU32 = AtomicU32::new(0);
/// The oldest held input is in a hook.
static BUSY: AtomicBool = AtomicBool::new(false);
/// A key was held since GetQueueStatus last asked the hook's thread about QS_SENDMESSAGE.
static FRESH: AtomicBool = AtomicBool::new(false);
static SERIAL: AtomicU32 = AtomicU32::new(0);

/// One piece of input as the message queue takes it.
pub(super) enum Item {
    /// The host's message or a synthesized one (message.rs enqueue_key_inner: the message,
    /// whether it makes WM_INPUT, a VK_PACKET key's character).
    Input(host::Message, bool, Option<u16>),
    Raw(RawEvent),
}

/// Input with what the hook is told of it.
pub(super) struct Held {
    pub item: Item,
    /// From SendInput or keybd_event (LLKHF_INJECTED).
    injected: bool,
    extra: u64,
    /// KBDLLHOOKSTRUCT time.
    time: u32,
    /// The host's time when its time limit started: when it was held, or when it became the
    /// next one for the hook.
    since: u32,
    serial: u32,
    in_hook: Option<InHook>,
}

/// The thread whose hook has a piece of input, and the guest stack pointer the hook was called
/// on (u32::MAX until it is).
#[derive(Clone, Copy)]
struct InHook {
    tid: u32,
    sp: u32,
}

/// What a hook is told of a key.
#[derive(Clone, Copy)]
struct Told {
    vkey: u8,
    /// A VK_PACKET key's is its character.
    scan: u32,
    extended: bool,
    down: bool,
    injected: bool,
    time: u32,
    extra: u64,
}

impl Held {
    /// Input of the host, or what comes behind it.
    pub(super) fn new(item: Item) -> Held {
        let now = host::host().time();
        let time = match &item {
            Item::Input(host::Message::KeyDown(k) | host::Message::KeyUp(k), ..) => {
                k.time.unwrap_or(now)
            }
            _ => now,
        };
        Held {
            item,
            injected: false,
            extra: 0,
            time,
            since: now,
            serial: SERIAL.fetch_add(1, Ordering::Relaxed),
            in_hook: None,
        }
    }

    fn is_key(&self) -> bool {
        self.told().is_some()
    }

    fn told(&self) -> Option<Told> {
        let Item::Input(msg, _, packet) = &self.item else {
            return None;
        };
        let (key, down) = match msg {
            host::Message::KeyDown(key) => (key, true),
            host::Message::KeyUp(key) => (key, false),
            _ => return None,
        };
        Some(Told {
            vkey: key.vkey,
            scan: packet.map_or(u32::from(key.scancode), u32::from),
            extended: key.extended,
            down,
            injected: self.injected,
            time: self.time,
            extra: self.extra,
        })
    }

    /// A key the program synthesized, with its KEYBDINPUT's time (0: now) and dwExtraInfo.
    pub(super) fn injected(item: Item, time: u32, extra: u64) -> Held {
        let held = Held::new(item);
        Held {
            injected: true,
            extra,
            time: if time != 0 { time } else { held.time },
            ..held
        }
    }

    fn late(&self, now: u32) -> bool {
        now.wrapping_sub(self.since) > TIMEOUT_MS
    }
}

/// hooks.rs: the hooks changed; `tid` installed the newest keyboard one (0: there is none).
pub(super) fn set_owner(tid: u32) {
    OWNER.store(tid, Ordering::Release);
}

pub(super) fn owner() -> u32 {
    OWNER.load(Ordering::Acquire)
}

/// Whether input is held.
pub(super) fn holding() -> bool {
    HELD.load(Ordering::Acquire) != 0
}

/// Whether input has to pass through here: a hook is installed, or input is still held.
pub(super) fn active() -> bool {
    owner() != 0 || holding()
}

/// Whether `msg` waits: a key, for the hook; other input, behind a key that waits.
pub(super) fn keeps(msg: &host::Message) -> bool {
    use host::Message::*;
    match msg {
        KeyDown(_) | KeyUp(_) => true,
        MouseDown(_)
        | MouseUp(_)
        | MouseMove(_)
        | MouseMotion(..)
        | MouseWheel(_)
        | MouseTo { .. }
        | MouseRebase { .. } => holding(),
        _ => false,
    }
}

/// Whether input waits for thread `tid` to call its hook (which ends its wait for messages).
pub(super) fn waiting(tid: u32) -> bool {
    holding() && owner() == tid && !BUSY.load(Ordering::Acquire)
}

/// Thread `tid`'s (wake bit, changed bit) of QS_SENDMESSAGE while a key waits for its hook;
/// `clear` (GetQueueStatus asked for it) clears the changed bit.
pub(super) fn take_bits(tid: u32, clear: bool) -> (u32, u32) {
    if !waiting(tid) {
        return (0, 0);
    }
    let fresh = if clear {
        FRESH.swap(false, Ordering::AcqRel)
    } else {
        FRESH.load(Ordering::Acquire)
    };
    let bit = super::QS_SENDMESSAGE;
    (bit, if fresh { bit } else { 0 })
}

/// The atomics, from the queue (under user32's lock, after each change of it).
fn publish(queue: &VecDeque<Held>) {
    HELD.store(
        u32::try_from(queue.len()).unwrap_or(u32::MAX),
        Ordering::Release,
    );
    BUSY.store(
        queue.front().is_some_and(|h| h.in_hook.is_some()),
        Ordering::Release,
    );
}

/// Add to the held input (`queue`: MessageQueue::held, under user32's lock).
pub(super) fn hold(queue: &mut VecDeque<Held>, held: Held) {
    if held.told().is_some() {
        FRESH.store(true, Ordering::Release);
    }
    queue.push_back(held);
    publish(queue);
}

/// Take the held input at `at` out of the queue and pass it on. A key whose time ran out is not
/// swallowed, whatever its hook says (LowLevelKeyboardProc: the system passes the message on).
/// With the oldest gone, what isn't a key follows at once, up to the next key, and that key's
/// time starts: now, or when the oldest's ran out, however late that is seen here.
fn pass_on(st: &mut super::State, at: usize, swallowed: bool, now: u32, notify: &mut DinputNotify) {
    let Some(done) = st.message_queue.held.remove(at) else {
        return;
    };
    let late = done.late(now);
    let start = if late {
        done.since.wrapping_add(TIMEOUT_MS)
    } else {
        now
    };
    st.enqueue_held(done.item, swallowed && !late, notify);
    if at == 0 {
        // (The oldest held is a key or nothing, so the next to be oldest is one too.)
        while st.message_queue.held.front().is_some_and(|h| !h.is_key()) {
            if let Some(other) = st.message_queue.held.pop_front() {
                st.enqueue_held(other.item, false, notify);
            }
        }
        if let Some(next) = st.message_queue.held.front_mut()
            && next.in_hook.is_none()
            // (The later of the two: neither is after `now`.)
            && now.wrapping_sub(next.since) > now.wrapping_sub(start)
        {
            next.since = start;
        }
    }
    // The hook's thread may be waiting for messages, in its hook or not: the rest is its now.
    if !st.message_queue.held.is_empty() {
        notify.wake_hook();
    }
}

/// Pass on what has waited past the time limit, and, when no hook is left, what is in none.
///
/// The limit is also the way out where nothing else takes a key out of the queue: a hook that
/// waits for something or shows a message box, one left by a longjmp that `reclaim` doesn't see,
/// and a thread terminated between taking the key and its hook's return.
pub(super) fn expire() {
    if !holding() {
        return;
    }
    let mut notify = DinputNotify::default();
    {
        let mut st = super::lock();
        // (With the lock taken: no key's time starts after `now`, which would read as late.)
        let now = host::host().time();
        while let Some(front) = st.message_queue.held.front() {
            let late = front.late(now);
            let unhooked = owner() == 0 && front.in_hook.is_none();
            if !(late || unhooked) {
                break;
            }
            if owner() != 0 {
                crate::faked::faked!(
                    kind: "differs",
                    "user32",
                    "a low-level keyboard hook that times out stays installed (Windows 7 on may remove it)"
                );
            }
            pass_on(&mut st, 0, false, now, &mut notify);
        }
        publish(&st.message_queue.held);
    }
    notify.fire();
}

/// Input taken to a hook. Dropping it passes it on, unless `swallowed`; so it goes on also when
/// the hook leaves by unwinding (a longjmp or an exception: runtime's CallbackJump).
struct Taken {
    serial: u32,
    swallowed: bool,
}

impl Drop for Taken {
    fn drop(&mut self) {
        finish(self.serial, self.swallowed);
    }
}

/// Take `serial` out of the queue and pass it on; nothing if that was done already, as when its
/// time ran out while the hook had it.
fn finish(serial: u32, swallowed: bool) {
    let mut notify = DinputNotify::default();
    {
        let mut st = super::lock();
        let now = host::host().time();
        let queue = &st.message_queue.held;
        let Some(at) = queue.iter().position(|h| h.serial == serial) else {
            return;
        };
        pass_on(&mut st, at, swallowed, now, &mut notify);
        publish(&st.message_queue.held);
    }
    notify.fire();
}

/// Mark the oldest held input as in thread `tid`'s hook, unless it is in one already: what the
/// hook is told (None for what isn't a key).
fn take(tid: u32) -> Option<(Taken, Option<Told>)> {
    let mut st = super::lock();
    let front = st.message_queue.held.front_mut()?;
    if front.in_hook.is_some() {
        return None;
    }
    front.in_hook = Some(InHook { tid, sp: u32::MAX });
    let taken = Taken {
        serial: front.serial,
        swallowed: false,
    };
    let told = front.told();
    publish(&st.message_queue.held);
    Some((taken, told))
}

/// The oldest held input in a hook of thread `tid` that `which` picks.
fn in_hook_of(tid: u32, which: impl Fn(InHook) -> bool) -> Option<u32> {
    let st = super::lock();
    let held = st.message_queue.held.iter();
    held.filter_map(|h| Some((h.serial, h.in_hook?)))
        .find(|&(_, hook)| hook.tid == tid && which(hook))
        .map(|(serial, _)| serial)
}

fn stack_pointer(ctx: &Context) -> u32 {
    #[cfg(feature = "x64")]
    if ctx.cpu.long_mode() {
        return ctx.cpu64.regs.rsp as u32;
    }
    ctx.cpu.regs.esp
}

/// Where the runtime doesn't unwind the host's stack for a longjmp or an exception out of a
/// hook, the program runs on inside our call of it. That is known here when it is back above
/// the stack the hook was called on.
fn reclaim(ctx: &Context) {
    let sp = stack_pointer(ctx);
    while let Some(serial) = in_hook_of(ctx.thread_id, |hook| sp > hook.sp) {
        finish(serial, false);
    }
}

/// Thread `tid` ended (its hooks are gone already). A key that was in its hook goes on as if
/// not swallowed: our choice, not recorded.
pub(super) fn thread_gone(tid: u32) {
    if !holding() {
        return;
    }
    while let Some(serial) = in_hook_of(tid, |_| true) {
        finish(serial, false);
    }
    expire();
}

/// On a thread looking at its messages: call its hooks for the input held for it, oldest first,
/// and pass on what they don't swallow. True if there was any.
pub(crate) fn deliver(ctx: &mut Context) -> bool {
    if !holding() {
        return false;
    }
    reclaim(ctx);
    let mut any = false;
    while owner() == ctx.thread_id {
        // (What this thread looks at too late goes on unseen.)
        expire();
        let Some((mut taken, told)) = take(ctx.thread_id) else {
            break;
        };
        if let Some(told) = told {
            taken.swallowed = call(ctx, told, taken.serial);
        }
        any = true;
    }
    // (A hook that unhooked itself leaves the rest to go on as it is.)
    if owner() == 0 {
        expire();
    }
    any
}

/// A synthesized key on the hook's own thread: the hook runs before SendInput returns. From
/// inside the hook it is entered again, and this key goes ahead of the one it is in.
pub(super) fn send(ctx: &mut Context, mut held: Held) {
    let tid = ctx.thread_id;
    let taken = {
        let mut st = super::lock();
        let queue = &mut st.message_queue.held;
        let next = queue
            .front()
            .is_none_or(|h| h.in_hook.is_some_and(|hook| hook.tid == tid));
        let taken = next.then(|| {
            held.in_hook = Some(InHook { tid, sp: u32::MAX });
            // (Next for the hook as of now.)
            held.since = host::host().time();
            let taken = Taken {
                serial: held.serial,
                swallowed: false,
            };
            (taken, held.told())
        });
        if next {
            queue.push_front(held);
            publish(queue);
        } else {
            hold(queue, held);
        }
        taken
    };
    if let Some((mut taken, Some(told))) = taken {
        taken.swallowed = call(ctx, told, taken.serial);
    }
}

/// Call this thread's hooks for the key `told` (held as `serial`); true when they swallow it.
fn call(ctx: &mut Context, told: Told, serial: u32) -> bool {
    const LLKHF_EXTENDED: u32 = 0x01;
    const LLKHF_INJECTED: u32 = 0x10;
    const LLKHF_ALTDOWN: u32 = 0x20;
    const LLKHF_UP: u32 = 0x80;
    let chain = super::hooks::ll_chain(ctx, WH_KEYBOARD_LL);
    if chain.is_empty() {
        return false;
    }
    // The key state is as before the key: the message and Alt are what they will be after it.
    let (alt, message) = {
        let st = super::lock();
        let alt = st.input.alt_after(told.vkey, told.down);
        let message = st.input.key_message(told.vkey, told.down);
        (alt, message as u32)
    };
    let mut flags = 0;
    for (set, flag) in [
        (told.extended, LLKHF_EXTENDED),
        (told.injected, LLKHF_INJECTED),
        (alt, LLKHF_ALTDOWN),
        (!told.down, LLKHF_UP),
    ] {
        if set {
            flags |= flag;
        }
    }
    // KBDLLHOOKSTRUCT: vkCode, scanCode, flags, time, dwExtraInfo (a ULONG_PTR, at 16 in
    // both widths).
    let words = [
        u32::from(told.vkey),
        told.scan,
        flags,
        told.time,
        told.extra as u32,
        (told.extra >> 32) as u32,
    ];
    let long_mode = ctx.cpu.long_mode();
    let count = if long_mode { 6 } else { 5 };
    // Below the stack, as inject_mouse's MSLLHOOKSTRUCT. (A 64-bit program's builtin may not
    // have set esp.)
    let saved_esp = ctx.cpu.regs.esp;
    #[cfg(feature = "x64")]
    let top = if long_mode {
        let rsp = ctx.cpu64.regs.rsp as u32;
        if saved_esp != 0 && saved_esp < rsp {
            saved_esp
        } else {
            rsp
        }
    } else {
        saved_esp
    };
    #[cfg(not(feature = "x64"))]
    let top = saved_esp;
    let Some(at) = top.checked_sub(0x40).map(|at| at & !0xf) else {
        return false;
    };
    for (i, v) in (0u32..).zip(words.iter().take(count)) {
        ctx.memory
            .write::<u32>(at.wrapping_add(i.wrapping_mul(4)), *v);
    }
    if let Some(h) = super::lock()
        .message_queue
        .held
        .iter_mut()
        .find(|h| h.serial == serial)
        && let Some(hook) = &mut h.in_hook
    {
        hook.sp = at;
    }
    ctx.cpu.regs.esp = at;
    let r = super::hooks::call_ll_hooks(ctx, chain, message, at);
    ctx.cpu.regs.esp = saved_esp;
    r != 0
}
