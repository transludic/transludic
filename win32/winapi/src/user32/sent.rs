// provenance-default: wine-informed (dlls/win32u/message.c send_inter_thread_message, wait_message_reply, peek_message's sent-message step, reply_message; server/queue.c send_message, receive_message, reply_message, msg_queue cleanup; our own structure)
//! Messages sent to a window of another thread of this process (issue 2213). SendMessage to
//! such a window queues the message for the window's thread (QS_SENDMESSAGE) and waits until
//! that thread runs the window procedure inside its own GetMessage or PeekMessage (or inside its
//! own outgoing send's wait) and replies. SendNotifyMessage and SendMessageCallback queue it and
//! return at once; a SendMessageCallback's result goes back to the sender, whose message
//! retrieval calls the callback. Wine: dlls/win32u/message.c process_message ->
//! send_inter_thread_message -> wait_message_reply / retrieve_reply; the receiver's
//! peek_message takes sent messages first (server/queue.c get_message, receive_message), runs
//! the procedure with its receive_info set (InSendMessageEx), and replies (reply_message).
//!
//! The queues live here, under their own lock (`SENT`), which is only ever held for a few
//! lines: never across a wait (`gil::wait_until`, `gil::blocking`), a guest call, or
//! message.rs's THREAD_MESSAGES lock (whose holder may take this one: the order is
//! THREAD_MESSAGES -> SENT). Waiting goes through `gil::wait_until`, which works in every
//! threading mode (turns, parallel, parked): it hands the turn over while it waits and looks
//! again when `gil::signal` is raised, which every change here does.
//!
//! Not here: messages from other processes (kernel32 xproc.rs, issue 1463) and same-thread
//! sends (a direct call, as on Windows).

use std::{
    cell::RefCell,
    sync::{Mutex, MutexGuard, PoisonError},
};

use runtime::Context;

/// InSendMessageEx's flags. Wine: include/winuser.h ISMEX_*.
pub(crate) const ISMEX_NOSEND: u32 = 0;
pub(crate) const ISMEX_SEND: u32 = 1;
pub(crate) const ISMEX_NOTIFY: u32 = 2;
pub(crate) const ISMEX_CALLBACK: u32 = 4;
pub(crate) const ISMEX_REPLIED: u32 = 8;

/// SendMessageTimeout's flags. Wine: include/winuser.h SMTO_*.
pub(crate) const SMTO_BLOCK: u32 = 0x1;
pub(crate) const SMTO_ABORTIFHUNG: u32 = 0x2;

const ERROR_ACCESS_DENIED: u32 = 5;
const ERROR_TIMEOUT: u32 = 1460;

/// A thread whose queue has had something waiting and which hasn't looked at it for this long
/// is hung (SMTO_ABORTIFHUNG). Wine: server/queue.c is_queue_hung (5 seconds).
const HUNG_MS: u32 = 5000;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    /// SendMessage(Timeout): the sender waits for the reply.
    Send,
    /// SendNotifyMessage: no reply.
    Notify,
    /// SendMessageCallback: the reply goes back to the sender as a CallbackResult.
    Callback { proc_: u32, data: u64 },
    /// A SendMessageCallback's reply, queued to its sender: the callback runs there.
    CallbackResult { proc_: u32, data: u64, result: u64 },
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum State {
    Queued,
    /// The receiver is running the window procedure.
    Running,
    Replied(u64),
    /// The receiver ended before it replied (Wine: free_message's STATUS_ACCESS_DENIED).
    Failed,
}

struct Entry {
    id: u64,
    from: u32,
    to: u32,
    hwnd: u32,
    msg: u32,
    w: u64,
    l: u64,
    /// The kind (A or W) of the API the sender called, if it said (wnd.rs MSG_KIND).
    wide: Option<bool>,
    kind: Kind,
    state: State,
    /// Nobody waits for the reply any more (the send timed out while the receiver ran it, or
    /// its sender ended): the receiver finishes it, and its reply drops the entry. (A send
    /// that times out before the receiver took it is removed instead: Wine's result_timeout.)
    abandoned: bool,
}

struct Queues {
    entries: Vec<Entry>,
    next_id: u64,
    /// Threads whose QS_SENDMESSAGE changed bit is set: a sent message arrived since they last
    /// asked (GetQueueStatus) or emptied their queue. Wine: server/queue.c set_queue_bits /
    /// clear_queue_bits.
    changed: Vec<u32>,
    /// When each thread last looked at its sent messages (host ms), for SMTO_ABORTIFHUNG.
    looked: Vec<(u32, u32)>,
}

static SENT: Mutex<Queues> = Mutex::new(Queues {
    entries: Vec::new(),
    next_id: 1,
    changed: Vec::new(),
    looked: Vec::new(),
});

fn queues() -> MutexGuard<'static, Queues> {
    SENT.lock().unwrap_or_else(PoisonError::into_inner)
}

thread_local! {
    /// The sent messages this thread is running, innermost last: (entry id, ISMEX_* flags).
    /// Wine: user_thread_info's receive_info chain.
    static RECEIVING: RefCell<Vec<(u64, u32)>> = const { RefCell::new(Vec::new()) };
}

/// THESEUS_SEND_INLINE=1: the old behaviour, every send a direct call on the sender's thread.
fn inline() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| host::env_var("THESEUS_SEND_INLINE").as_deref() == Some("1"))
}

/// What a send from the calling thread to a window of thread `owner` does.
pub(crate) enum Route {
    /// The calling thread's own window (or THESEUS_SEND_INLINE): call the procedure now.
    Direct,
    /// Another live thread's window: queue it there.
    Queue,
    /// The owner has ended: nothing runs (Wine: process_message's is_exiting_thread, FALSE).
    Gone,
}

pub(crate) fn route(ctx: &Context, owner: u32) -> Route {
    if owner == ctx.thread_id || owner == 0 {
        return Route::Direct;
    }
    if inline() {
        crate::faked::faked!(
            kind: "differs",
            "user32",
            "THESEUS_SEND_INLINE=1: a message sent to another thread's window runs on the sender's thread"
        );
        return Route::Direct;
    }
    if crate::kernel32::thread_alive(owner) {
        Route::Queue
    } else {
        Route::Gone
    }
}

/// Wake thread `tid` (and any other waiter) to look at its sent messages: its GetMessage on
/// THREAD_MESSAGE_POSTED, and every `gil::wait_until`.
fn wake() {
    super::message::wake_thread_readers();
    crate::gil::signal();
}

fn push(q: &mut Queues, e: Entry) {
    if !q.changed.contains(&e.to) {
        q.changed.push(e.to);
    }
    q.entries.push(e);
}

/// A SendMessageCallback's reply `result`, queued to its sender `to`: the callback runs there
/// (Wine: server/queue.c store_message_result queues it as a MSG_CALLBACK_RESULT).
fn push_callback_result(
    q: &mut Queues,
    to: u32,
    hwnd: u32,
    msg: u32,
    proc_: u32,
    data: u64,
    result: u64,
) {
    let id = q.next_id;
    q.next_id = q.next_id.wrapping_add(1);
    push(
        q,
        Entry {
            id,
            from: 0,
            to,
            hwnd,
            msg,
            w: 0,
            l: 0,
            wide: None,
            kind: Kind::CallbackResult {
                proc_,
                data,
                result,
            },
            state: State::Queued,
            abandoned: false,
        },
    );
}

/// Thread `tid`'s sent queue is empty: its QS_SENDMESSAGE changed bit clears (Wine:
/// server/queue.c remove_queue_message -> clear_queue_bits(QS_SENDMESSAGE)).
fn clear_changed_if_empty(q: &mut Queues, tid: u32) {
    if !q
        .entries
        .iter()
        .any(|e| e.to == tid && e.state == State::Queued)
    {
        q.changed.retain(|&t| t != tid);
    }
}

/// Whether a sent message, or a key for its low-level hook, waits for thread `tid` to run it.
pub(crate) fn waiting(tid: u32) -> bool {
    if super::llkeys::waiting(tid) {
        return true;
    }
    queues()
        .entries
        .iter()
        .any(|e| e.to == tid && e.state == State::Queued)
}

/// How many sent messages wait for thread `tid` (tests: a receiver waits until all arrived).
#[cfg(test)]
pub(crate) fn queued_for(tid: u32) -> usize {
    queues()
        .entries
        .iter()
        .filter(|e| e.to == tid && e.state == State::Queued)
        .count()
}

/// Thread `tid`'s (wake bit, changed bit) of QS_SENDMESSAGE, each QS_SENDMESSAGE or 0, read
/// together; `clear` (GetQueueStatus asked for it) clears the changed bit in the same step.
pub(crate) fn take_bits(tid: u32, clear: bool) -> (u32, u32) {
    let mut q = queues();
    let waiting = q
        .entries
        .iter()
        .any(|e| e.to == tid && e.state == State::Queued);
    let changed = q.changed.contains(&tid);
    if clear {
        q.changed.retain(|&t| t != tid);
    }
    let bit = |set| if set { super::QS_SENDMESSAGE } else { 0 };
    (bit(waiting), bit(changed))
}

/// Whether thread `tid` is hung: it has sent messages waiting and hasn't looked for HUNG_MS.
/// Wine: server/queue.c is_queue_hung (any queue bit set and no access for 5 s); here only the
/// sent messages count as waiting, since only those wait on a reader here.
fn hung(q: &Queues, tid: u32) -> bool {
    let pending = q
        .entries
        .iter()
        .any(|e| e.to == tid && e.state == State::Queued);
    let now = host::host().time();
    pending
        && q.looked
            .iter()
            .find(|(t, _)| *t == tid)
            .is_some_and(|&(_, at)| now.wrapping_sub(at) > HUNG_MS)
}

/// Thread `tid` made its message queue (its first window): the queue counts as looked at
/// from now, so a thread that never pumps becomes hung after HUNG_MS. Wine: server/window.c
/// create_window -> init_thread_queue -> create_msg_queue (access_time = now).
pub(crate) fn queue_created(tid: u32) {
    let mut q = queues();
    if !q.looked.iter().any(|(t, _)| *t == tid) {
        note_looked(&mut q, tid);
    }
}

/// Thread `tid` waits for its messages (MsgWaitForMultipleObjects, WaitMessage): it counts as
/// looking at its queue. Wine: server/queue.c set_queue_mask (access_time = now).
pub(crate) fn looked(tid: u32) {
    note_looked(&mut queues(), tid);
}

fn note_looked(q: &mut Queues, tid: u32) {
    let now = host::host().time();
    match q.looked.iter_mut().find(|(t, _)| *t == tid) {
        Some(e) => e.1 = now,
        None => q.looked.push((tid, now)),
    }
}

/// SendMessage(Timeout) to `hwnd`, a window of thread `to` (another live thread): queued there,
/// and this thread waits for the reply, running the messages sent to it meanwhile unless
/// SMTO_BLOCK (Wine: wait_message_reply). `timeout`: ms, None for none. None when it failed:
/// timed out or hung (ERROR_TIMEOUT), or the receiver ended first (ERROR_ACCESS_DENIED).
#[allow(clippy::too_many_arguments)]
pub(crate) fn send(
    ctx: &mut Context,
    to: u32,
    hwnd: u32,
    msg: u32,
    w: u64,
    l: u64,
    wide: Option<bool>,
    flags: u32,
    timeout: Option<u32>,
) -> Option<u64> {
    let me = ctx.thread_id;
    let id = {
        let mut q = queues();
        // Wine: server/queue.c send_message refuses with STATUS_TIMEOUT before queueing.
        if flags & SMTO_ABORTIFHUNG != 0 && hung(&q, to) {
            drop(q);
            crate::kernel32::set_last_error(ERROR_TIMEOUT);
            return None;
        }
        let id = q.next_id;
        q.next_id = q.next_id.wrapping_add(1);
        push(
            &mut q,
            Entry {
                id,
                from: me,
                to,
                hwnd,
                msg,
                w,
                l,
                wide,
                kind: Kind::Send,
                state: State::Queued,
                abandoned: false,
            },
        );
        id
    };
    wake();
    let deadline = timeout.map(|ms| host::host().time().wrapping_add(ms));
    let block = flags & SMTO_BLOCK != 0;
    // On the main thread, messages other processes sent to this one's windows run meanwhile
    // too (they arrive without a signal: looked for every few ms), so a cross-thread send
    // waiting on a thread that is itself waiting on another process doesn't wait for good.
    let foreign = me == super::message::MAIN_THREAD_ID && !block;
    enum Got {
        Reply(u64),
        Failed,
        Incoming,
        Foreign,
    }
    loop {
        let got = crate::gil::wait_until(
            deadline,
            || {
                let mut q = queues();
                let at = q.entries.iter().position(|e| e.id == id);
                match at.and_then(|i| q.entries.get(i).map(|e| (i, e.state))) {
                    Some((i, State::Replied(r))) => {
                        q.entries.remove(i);
                        Some(Got::Reply(r))
                    }
                    Some((i, State::Failed)) => {
                        q.entries.remove(i);
                        Some(Got::Failed)
                    }
                    None => Some(Got::Failed),
                    Some(_) => {
                        if !block
                            && (super::llkeys::waiting(me)
                                || q.entries
                                    .iter()
                                    .any(|e| e.to == me && e.state == State::Queued))
                        {
                            Some(Got::Incoming)
                        } else {
                            (foreign && crate::kernel32::xproc::sends_waiting())
                                .then_some(Got::Foreign)
                        }
                    }
                }
            },
            || (foreign && crate::kernel32::xproc::linked()).then_some(5),
        );
        match got {
            Some(Got::Reply(r)) => return Some(r),
            Some(Got::Failed) => {
                crate::kernel32::set_last_error(ERROR_ACCESS_DENIED);
                return None;
            }
            // Messages sent to this thread while it waits run now (Wine: wait_message_reply's
            // process_sent_messages), so two threads sending to each other don't deadlock.
            Some(Got::Incoming) => {
                process(ctx);
            }
            // (Wine: process_sent_messages runs other processes' sends too; review round 1,
            // finding 6.)
            Some(Got::Foreign) => {
                super::message::run_foreign_sends(ctx);
            }
            None => {
                // Timed out. Wine: server/queue.c result_timeout: a message the receiver hasn't
                // taken yet is removed from its queue (remove_queue_message, which clears its
                // QS_SENDMESSAGE bits once its sent list is empty), so it never runs; one it is
                // running finishes, its reply dropped.
                let mut q = queues();
                if let Some(i) = q.entries.iter().position(|e| e.id == id) {
                    match q.entries.get(i).map(|e| e.state) {
                        Some(State::Running) => {
                            if let Some(e) = q.entries.get_mut(i) {
                                e.abandoned = true;
                            }
                        }
                        // Queued; or replied or failed just now, after the last look.
                        _ => {
                            q.entries.remove(i);
                            clear_changed_if_empty(&mut q, to);
                        }
                    }
                }
                drop(q);
                crate::kernel32::set_last_error(ERROR_TIMEOUT);
                return None;
            }
        }
    }
}

/// SendNotifyMessage (callback None) or SendMessageCallback (Some((proc, data))) to `hwnd` of
/// thread `to`: queued there; nothing waits (Wine: send_inter_thread_message returns 1 for
/// MSG_NOTIFY and MSG_CALLBACK).
#[allow(clippy::too_many_arguments)]
pub(crate) fn post(
    ctx: &Context,
    to: u32,
    hwnd: u32,
    msg: u32,
    w: u64,
    l: u64,
    wide: Option<bool>,
    callback: Option<(u32, u64)>,
) {
    let kind = match callback {
        Some((proc_, data)) => Kind::Callback { proc_, data },
        None => Kind::Notify,
    };
    {
        let mut q = queues();
        let id = q.next_id;
        q.next_id = q.next_id.wrapping_add(1);
        push(
            &mut q,
            Entry {
                id,
                from: ctx.thread_id,
                to,
                hwnd,
                msg,
                w,
                l,
                wide,
                kind,
                state: State::Queued,
                abandoned: false,
            },
        );
    }
    wake();
}

/// Run the messages sent to the calling thread, oldest first, each window procedure on this
/// thread, and reply. True if any ran. Called by PeekMessage and GetMessage before they look
/// at posted messages, and by a waiting sender. Wine: dlls/win32u/message.c peek_message (the
/// sent-message types: MSG_ASCII/UNICODE/OTHER_PROCESS ISMEX_SEND, MSG_NOTIFY ISMEX_NOTIFY,
/// MSG_CALLBACK ISMEX_CALLBACK, MSG_CALLBACK_RESULT call_sendmsg_callback).
pub(crate) fn process(ctx: &mut Context) -> bool {
    // (A low-level keyboard hook is called as a sent message is.)
    super::llkeys::deliver(ctx);
    let me = ctx.thread_id;
    let mut ran = false;
    loop {
        let next = {
            let mut q = queues();
            note_looked(&mut q, me);
            let found = q
                .entries
                .iter_mut()
                .find(|e| e.to == me && e.state == State::Queued)
                .map(|e| {
                    e.state = State::Running;
                    (e.id, e.hwnd, e.msg, e.w, e.l, e.wide, e.kind)
                });
            // The queue is empty now: QS_SENDMESSAGE's bits clear (Wine: receive_message's
            // clear_queue_bits once the SEND_MESSAGE list is empty).
            if !q
                .entries
                .iter()
                .any(|e| e.to == me && e.state == State::Queued)
            {
                q.changed.retain(|&t| t != me);
            }
            found
        };
        let Some((id, hwnd, msg, w, l, wide, kind)) = next else {
            return ran;
        };
        ran = true;
        let flags = match kind {
            Kind::CallbackResult {
                proc_,
                data,
                result,
            } => {
                queues().entries.retain(|e| e.id != id);
                call_callback(ctx, proc_, hwnd, msg, data, result);
                continue;
            }
            Kind::Send => ISMEX_SEND,
            Kind::Notify => ISMEX_NOTIFY,
            Kind::Callback { .. } => ISMEX_CALLBACK,
        };
        RECEIVING.with(|r| r.borrow_mut().push((id, flags)));
        let result = match wide {
            Some(wide) => {
                super::wnd::send_kind(wide, || super::wnd::send_message_wide(ctx, hwnd, msg, w, l))
            }
            None => super::wnd::send_message_wide(ctx, hwnd, msg, w, l),
        };
        let done = RECEIVING.with(|r| r.borrow_mut().pop());
        // (After a ReplyMessage the procedure's result is dropped: Wine's peek_message replies
        // only while receive_info is still this message's unreplied one.)
        if !done.is_some_and(|(_, f)| f & ISMEX_REPLIED != 0) {
            reply(id, result);
        }
    }
}

/// The receiver's answer to entry `id`: the waiting sender gets `result`; a callback's result
/// is queued to its sender; a notify's is dropped.
fn reply(id: u64, result: u64) {
    let mut wake_now = false;
    {
        let mut q = queues();
        let Some(i) = q.entries.iter().position(|e| e.id == id) else {
            return;
        };
        let Some(e) = q.entries.get_mut(i) else {
            return;
        };
        match e.kind {
            Kind::Send if !e.abandoned && e.state != State::Failed => {
                e.state = State::Replied(result);
                wake_now = true;
            }
            Kind::Callback { proc_, data } if !e.abandoned => {
                let (from, hwnd, msg) = (e.from, e.hwnd, e.msg);
                q.entries.remove(i);
                push_callback_result(&mut q, from, hwnd, msg, proc_, data, result);
                wake_now = true;
            }
            _ => {
                q.entries.remove(i);
            }
        }
    }
    if wake_now {
        wake();
    }
}

/// A SendMessageCallback's SENDASYNCPROC (stdcall: hwnd, msg, data, result). Wine:
/// dlls/win32u/message.c call_sendmsg_callback (a NULL callback isn't called).
fn call_callback(ctx: &mut Context, proc_: u32, hwnd: u32, msg: u32, data: u64, result: u64) {
    if proc_ == 0 {
        return;
    }
    let Some(f) = ctx.try_indirect32(proc_) else {
        crate::guest::bad_pointer("SendMessageCallback callback", proc_);
        return;
    };
    // (Four arguments, as a window procedure's: HWND, UINT, ULONG_PTR, LRESULT.)
    super::wide::call_window(ctx, f, hwnd, msg, data, result);
}

/// InSendMessageEx: the flags of the sent message this thread is running (ISMEX_NOSEND if
/// none). Wine: dlls/win32u/message.c get_send_message_flags (receive_info->flags).
pub(crate) fn receive_flags() -> u32 {
    RECEIVING.with(|r| r.borrow().last().map_or(ISMEX_NOSEND, |&(_, f)| f))
}

/// ReplyMessage: answer the sent message this thread is running now, so its sender goes on;
/// the procedure's own return value is then dropped. FALSE outside a sent message. A notify's
/// gets no reply and no ISMEX_REPLIED; a second reply does nothing. Wine:
/// dlls/win32u/message.c NtUserReplyMessage -> reply_message (TRUE whenever receive_info is
/// set); user32 tests msg.c insendmessage_wnd_proc.
pub(crate) fn reply_message(result: u64) -> bool {
    let Some((id, flags)) = RECEIVING.with(|r| r.borrow().last().copied()) else {
        return false;
    };
    if flags & (ISMEX_NOTIFY | ISMEX_REPLIED) != 0 {
        return true;
    }
    RECEIVING.with(|r| {
        if let Some(top) = r.borrow_mut().last_mut() {
            top.1 |= ISMEX_REPLIED;
        }
    });
    reply(id, result);
    true
}

/// Window `hwnd` was destroyed: the messages sent to it that its thread hasn't taken yet go.
/// A send's sender gets 0 (FALSE, ERROR_ACCESS_DENIED), a SendMessageCallback's callback runs
/// on its sender with result 0, a notify is dropped. One the thread is running goes on. Wine:
/// server/window.c destroy_window -> server/queue.c queue_cleanup_window -> remove_queue_message
/// -> free_message (store_message_result(result, 0, STATUS_ACCESS_DENIED), which queues a
/// callback's result to its sender).
pub(crate) fn window_destroyed(hwnd: u32) {
    let mut wake_now = false;
    {
        let mut q = queues();
        let mut results = Vec::new();
        let mut receivers = Vec::new();
        q.entries.retain_mut(|e| {
            if e.hwnd != hwnd
                || e.state != State::Queued
                || matches!(e.kind, Kind::CallbackResult { .. })
            {
                return true;
            }
            receivers.push(e.to);
            match e.kind {
                Kind::Send if !e.abandoned => {
                    e.state = State::Failed;
                    wake_now = true;
                    true
                }
                Kind::Callback { proc_, data } if !e.abandoned => {
                    results.push((e.from, e.msg, proc_, data));
                    false
                }
                _ => false,
            }
        });
        for (from, msg, proc_, data) in results {
            push_callback_result(&mut q, from, hwnd, msg, proc_, data, 0);
            wake_now = true;
        }
        for tid in receivers {
            clear_changed_if_empty(&mut q, tid);
        }
    }
    if wake_now {
        wake();
    }
}

/// Thread `tid` ended: what was sent to it fails (its senders get 0, Wine: msg_queue_destroy
/// -> free_message STATUS_ACCESS_DENIED), callback results for it go, and what it sent and no
/// longer waits for is abandoned (its receivers still run it).
pub(crate) fn receiver_gone(tid: u32) {
    {
        let mut q = queues();
        // A SendMessageCallback to it that nobody gave up on, taken or not: its callback runs on
        // its sender with result 0 (Wine: msg_queue_destroy -> empty_msg_list -> free_message and
        // cleanup_results -> reply_message, both store_message_result, which queues the callback
        // to the sender; as window_destroyed does).
        let results: Vec<(u32, u32, u32, u32, u64)> = q
            .entries
            .iter()
            .filter(|e| e.to == tid && e.from != tid && !e.abandoned)
            .filter_map(|e| match e.kind {
                Kind::Callback { proc_, data } => Some((e.from, e.hwnd, e.msg, proc_, data)),
                _ => None,
            })
            .collect();
        q.entries.retain(|e| {
            !(e.to == tid && (e.kind != Kind::Send || e.abandoned))
                && !(e.from == tid && matches!(e.state, State::Replied(_) | State::Failed))
        });
        for e in q.entries.iter_mut() {
            if e.to == tid {
                e.state = State::Failed;
            }
            if e.from == tid {
                e.abandoned = true;
            }
        }
        q.changed.retain(|&t| t != tid);
        q.looked.retain(|&(t, _)| t != tid);
        for (from, hwnd, msg, proc_, data) in results {
            push_callback_result(&mut q, from, hwnd, msg, proc_, data, 0);
        }
    }
    wake();
}

/// InSendMessage: whether this thread is running a message another thread sent it
/// (SendMessage, SendNotifyMessage or SendMessageCallback). Wine: dlls/user32/message.c
/// InSendMessage (InSendMessageEx & (ISMEX_SEND | ISMEX_NOTIFY | ISMEX_CALLBACK)).
#[win32_derive::dllexport(nolock)]
pub fn InSendMessage(_ctx: &mut Context) -> bool {
    receive_flags() & (ISMEX_SEND | ISMEX_NOTIFY | ISMEX_CALLBACK) != 0
}

/// InSendMessageEx: ISMEX_SEND, ISMEX_NOTIFY or ISMEX_CALLBACK for the message another thread
/// sent that this thread is running (with ISMEX_REPLIED after ReplyMessage), ISMEX_NOSEND
/// otherwise. Wine: dlls/user32/message.c InSendMessageEx -> NtUserGetThreadState
/// (UserThreadStateInSendMessage: get_send_message_flags).
#[win32_derive::dllexport(nolock)]
pub fn InSendMessageEx(_ctx: &mut Context, _lpReserved: u32) -> u32 {
    receive_flags()
}

/// ReplyMessage for code inside winapi; a program's call enters in wide.rs.
#[allow(dead_code)]
pub fn ReplyMessage(_ctx: &mut Context, lResult: u32) -> bool {
    reply_message(lResult.into())
}

/// SendMessageCallback: this thread's window runs the message now and the callback gets its
/// result at once; another thread's window gets it queued, TRUE at once, and the callback runs
/// on this thread in a later GetMessage/PeekMessage (or send wait) once that thread replied. A
/// NULL callback with data 1 is queued even to this thread's own window (Wine: "don't wait
/// for the result"). Broadcast, pointer-message refusal (ERROR_MESSAGE_SYNC_ONLY) and other
/// processes' windows: see the faked! lines. Wine: dlls/win32u/message.c
/// send_message_callback -> process_message.
#[allow(clippy::too_many_arguments)]
pub(super) fn send_message_callback(
    ctx: &mut Context,
    hwnd: u32,
    msg: u32,
    w: u64,
    l: u64,
    callback: u32,
    data: u64,
    wide: bool,
) -> bool {
    if msg < 0x400 && (w != 0 || l != 0) {
        // (Below WM_USER: a system message, some of which carry pointers.)
        crate::faked::faked!(
            kind: "differs",
            "user32",
            "SendMessageCallback: a message whose parameters may be pointers isn't refused (Windows: ERROR_MESSAGE_SYNC_ONLY for pointer messages)"
        );
    }
    let owner = super::wnd::with_window(super::HWND::from_raw(hwnd), |wi| wi.tid);
    let Some(owner) = owner else {
        crate::faked::faked!(
            "user32",
            "SendMessageCallback to HWND_BROADCAST or another process's window: refused (ERROR_INVALID_WINDOW_HANDLE)"
        );
        crate::kernel32::set_last_error(1400); // ERROR_INVALID_WINDOW_HANDLE
        return false;
    };
    let queue_to_self = callback == 0 && data == 1;
    match route(ctx, owner) {
        Route::Gone => false,
        Route::Queue => {
            post(
                ctx,
                owner,
                hwnd,
                msg,
                w,
                l,
                Some(wide),
                Some((callback, data)),
            );
            true
        }
        Route::Direct if queue_to_self => {
            post(
                ctx,
                ctx.thread_id,
                hwnd,
                msg,
                w,
                l,
                Some(wide),
                Some((0, 1)),
            );
            true
        }
        Route::Direct => {
            let r =
                super::wnd::send_kind(wide, || super::wnd::send_message_wide(ctx, hwnd, msg, w, l));
            call_callback(ctx, callback, hwnd, msg, data, r);
            true
        }
    }
}

// The program's calls of these enter in wide.rs; what follows is for code inside winapi.

#[allow(dead_code)]
pub fn SendMessageCallbackW(
    ctx: &mut Context,
    hWnd: super::HWND,
    Msg: u32,
    wParam: u32,
    lParam: u32,
    lpResultCallBack: u32,
    dwData: u32,
) -> bool {
    let (w, l) = (wParam.into(), lParam.into());
    let data = dwData.into();
    send_message_callback(ctx, hWnd.to_raw(), Msg, w, l, lpResultCallBack, data, true)
}

#[allow(dead_code)]
pub fn SendMessageCallbackA(
    ctx: &mut Context,
    hWnd: super::HWND,
    Msg: u32,
    wParam: u32,
    lParam: u32,
    lpResultCallBack: u32,
    dwData: u32,
) -> bool {
    let (w, l) = (wParam.into(), lParam.into());
    let data = dwData.into();
    send_message_callback(ctx, hWnd.to_raw(), Msg, w, l, lpResultCallBack, data, false)
}
