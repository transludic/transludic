//! Keys on their way to the WH_KEYBOARD_LL hooks. The hook runs on the thread that installed it,
//! when that thread looks at its messages (Microsoft: "LowLevelKeyboardProc callback function"),
//! so while one is installed a key is held here before it changes the key state or posts a
//! message, and the input behind it waits its turn. A nonzero result of the hook swallows the
//! key. A thread that doesn't look for `TIMEOUT_MS` lets its keys go on unseen.
//!
//! The held input is in user32's state (MessageQueue::held); what is read with that lock taken,
//! or while waiting, is in the atomics here.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use runtime::Context;

use super::{message::DinputNotify, rawinput::RawEvent};

const WH_KEYBOARD_LL: i32 = 13;
/// The longest a hook's thread is waited for (LowLevelKeyboardProc, LowLevelHooksTimeout: the
/// most Windows 10 version 1709 and later take is 1000 ms).
pub(super) const TIMEOUT_MS: u32 = 1000;

/// The thread that installed the newest WH_KEYBOARD_LL hook; 0 with none.
static OWNER: AtomicU32 = AtomicU32::new(0);
/// How much input is held, what is in the hook now included.
static HELD: AtomicU32 = AtomicU32::new(0);
/// The hook's thread is in the hook: its message pumps take no further key meanwhile.
static CALLING: AtomicBool = AtomicBool::new(false);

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
    /// The host's time when it was held.
    since: u32,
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
        }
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
    holding() && owner() == tid && !CALLING.load(Ordering::Acquire)
}

/// Add to the held input (`queue`: MessageQueue::held, under user32's lock).
pub(super) fn hold(queue: &mut std::collections::VecDeque<Held>, held: Held) {
    queue.push_back(held);
    HELD.fetch_add(1, Ordering::AcqRel);
}

fn done() {
    HELD.fetch_sub(1, Ordering::AcqRel);
}

/// Pass on, unseen by the hook, what its thread has not taken in time, or everything when no
/// hook is left.
pub(super) fn expire() {
    if !holding() {
        return;
    }
    let now = host::host().time();
    let mut notify = DinputNotify::default();
    {
        let mut st = super::lock();
        while let Some(front) = st.message_queue.held.front() {
            let no_hook = owner() == 0 && !CALLING.load(Ordering::Acquire);
            if !(no_hook || front.late(now)) {
                break;
            }
            let Some(held) = st.message_queue.held.pop_front() else {
                break;
            };
            if owner() != 0 {
                crate::faked::faked!(
                    kind: "differs",
                    "user32",
                    "a low-level keyboard hook that times out stays installed (Windows 7 on may remove it)"
                );
            }
            st.enqueue_held(held.item, false, &mut notify);
            done();
        }
    }
    notify.fire();
}

/// The hook's thread is in the hook until this is dropped.
struct Calling(bool);

impl Calling {
    fn enter() -> Calling {
        Calling(CALLING.swap(true, Ordering::AcqRel))
    }
}

impl Drop for Calling {
    fn drop(&mut self) {
        CALLING.store(self.0, Ordering::Release);
    }
}

/// On a thread looking at its messages: call its hooks for the input held for it, oldest first,
/// and pass on what they don't swallow. True if there was any.
pub(crate) fn deliver(ctx: &mut Context) -> bool {
    if !holding() || owner() != ctx.thread_id || CALLING.load(Ordering::Acquire) {
        return false;
    }
    let mut any = false;
    {
        let _calling = Calling::enter();
        while owner() == ctx.thread_id {
            let next = super::lock().message_queue.held.pop_front();
            let Some(held) = next else {
                break;
            };
            let swallowed = !held.late(host::host().time()) && call(ctx, &held);
            finish(held.item, swallowed);
            done();
            any = true;
        }
    }
    // (A hook that unhooked itself leaves the rest to go on as it is.)
    if owner() == 0 {
        expire();
    }
    any
}

/// A synthesized key on the hook's own thread: the hook runs before SendInput returns. (Also
/// from inside the hook, which is then entered again.)
pub(super) fn send(ctx: &mut Context, held: Held) {
    let swallowed = {
        let _calling = Calling::enter();
        call(ctx, &held)
    };
    finish(held.item, swallowed);
}

fn finish(item: Item, swallowed: bool) {
    let mut notify = DinputNotify::default();
    super::lock().enqueue_held(item, swallowed, &mut notify);
    notify.fire();
}

/// Call this thread's hooks for `held`, if it is a key; true when they swallow it.
fn call(ctx: &mut Context, held: &Held) -> bool {
    const LLKHF_EXTENDED: u32 = 0x01;
    const LLKHF_INJECTED: u32 = 0x10;
    const LLKHF_ALTDOWN: u32 = 0x20;
    const LLKHF_UP: u32 = 0x80;
    let Item::Input(msg, _, packet) = &held.item else {
        return false;
    };
    let (key, down) = match msg {
        host::Message::KeyDown(key) => (key, true),
        host::Message::KeyUp(key) => (key, false),
        _ => return false,
    };
    let chain = super::hooks::ll_chain(ctx, WH_KEYBOARD_LL);
    if chain.is_empty() {
        return false;
    }
    // The key state is as before the key: the message and Alt are what they will be after it.
    let alt = super::lock().input.alt_after(key.vkey, down);
    let message = super::message::key_message(key.vkey, down, alt) as u32;
    let mut flags = 0;
    for (set, flag) in [
        (key.extended, LLKHF_EXTENDED),
        (held.injected, LLKHF_INJECTED),
        (alt, LLKHF_ALTDOWN),
        (!down, LLKHF_UP),
    ] {
        if set {
            flags |= flag;
        }
    }
    // KBDLLHOOKSTRUCT: vkCode, scanCode (a VK_PACKET key's is its character), flags, time,
    // dwExtraInfo (a ULONG_PTR, at 16 in both widths).
    let words = [
        u32::from(key.vkey),
        packet.map_or(u32::from(key.scancode), u32::from),
        flags,
        held.time,
        held.extra as u32,
        (held.extra >> 32) as u32,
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
    ctx.cpu.regs.esp = at;
    let r = super::hooks::call_ll_hooks(ctx, chain, message, at);
    ctx.cpu.regs.esp = saved_esp;
    r != 0
}
