//! Mailslots (CreateMailslotA/W): an in-process queue of messages under a name
//! `\\.\mailslot\...`. The mailslot handle reads whole messages, oldest first, waiting up to
//! its read timeout; clients opened with CreateFile on the name write them. Only this process
//! sees the name: mailslots of other processes or machines aren't reachable (logged when a
//! client name isn't local; `\\*\mailslot\...` reaches only this one's).
// provenance-default: wine-informed (dlls/kernel32/sync.c CreateMailslotW, GetMailslotInfo,
// SetMailslotInfo; server/mailslot.c)

#![allow(non_snake_case)]

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};

use runtime::Context;

use super::{Object, lock, set_last_error};
use crate::{HANDLE, Ptr};

const ERROR_PATH_NOT_FOUND: u32 = 3;
const ERROR_ACCESS_DENIED: u32 = 5;
const ERROR_INVALID_HANDLE: u32 = 6;
const ERROR_SEM_TIMEOUT: u32 = 121;
const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
const ERROR_INVALID_NAME: u32 = 123;
const ERROR_ALREADY_EXISTS: u32 = 183;
const ERROR_FILENAME_EXCED_RANGE: u32 = 206;
const MAILSLOT_WAIT_FOREVER: u32 = u32::MAX;
const MAILSLOT_NO_MESSAGE: u32 = u32::MAX;

#[derive(Default)]
pub struct Slot {
    msgs: VecDeque<Vec<u8>>,
    max_msg: u32,
    /// Read timeout in ms (MAILSLOT_WAIT_FOREVER: none).
    timeout: u32,
}

/// A handle's object: the mailslot itself (reads) or a client of it (writes).
pub struct MailslotEnd {
    slot: Arc<Mutex<Slot>>,
    server: bool,
    /// The registered name (the server's, removed when it closes).
    name: String,
    pub(super) refs: u32,
    /// A client opened with write access (NtWriteFile checks the handle's access).
    write: bool,
}

fn guard(s: &Mutex<Slot>) -> std::sync::MutexGuard<'_, Slot> {
    s.lock().unwrap_or_else(|e| e.into_inner())
}

/// The live mailslots by upper-cased name (OBJ_CASE_INSENSITIVE).
static NAMES: Mutex<Option<HashMap<String, Arc<Mutex<Slot>>>>> = Mutex::new(None);

fn names<R>(f: impl FnOnce(&mut HashMap<String, Arc<Mutex<Slot>>>) -> R) -> R {
    let mut g = NAMES.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(HashMap::new))
}

impl Drop for MailslotEnd {
    /// The mailslot's last handle closed: its name is free (clients keep their queue, unread).
    fn drop(&mut self) {
        if self.server {
            names(|n| {
                if n.get(&self.name)
                    .is_some_and(|s| Arc::ptr_eq(s, &self.slot))
                {
                    n.remove(&self.name);
                }
            });
        }
    }
}

/// The mailslot part of a name, upper-cased: Some for `\\.\mailslot\x` (also `//./mailslot/x`),
/// the only form a mailslot is created under or opened locally.
pub(crate) fn mailslot_name(name: &str) -> Option<String> {
    let n = name.replace('/', "\\").to_ascii_uppercase();
    n.strip_prefix(r"\\.\MAILSLOT\")
        .filter(|rest| !rest.is_empty())
        .map(|rest| format!(r"\\.\MAILSLOT\{rest}"))
}

fn end(h: HANDLE) -> Option<(Arc<Mutex<Slot>>, bool)> {
    end_access(h).map(|(slot, server, _)| (slot, server))
}

/// A mailslot handle's queue, whether it is the mailslot itself, and whether it may write.
fn end_access(h: HANDLE) -> Option<(Arc<Mutex<Slot>>, bool, bool)> {
    match lock().objects.get(h) {
        Some(Object::Mailslot(m)) => Some((m.slot.clone(), m.server, m.write)),
        _ => None,
    }
}

fn create(name: Option<String>, max_msg: u32, timeout: u32) -> HANDLE {
    // Wine: CreateMailslotW: no name fails RtlDosPathNameToNtPathName_U (ERROR_PATH_NOT_FOUND);
    // an NT path of MAX_PATH characters or more is ERROR_FILENAME_EXCED_RANGE; a path outside
    // \??\MAILSLOT\ is STATUS_OBJECT_NAME_INVALID (ERROR_INVALID_NAME); an existing name
    // STATUS_OBJECT_NAME_COLLISION (ERROR_ALREADY_EXISTS).
    let Some(name) = name else {
        set_last_error(ERROR_PATH_NOT_FOUND);
        return HANDLE::invalid();
    };
    let Some(key) = mailslot_name(&name) else {
        set_last_error(ERROR_INVALID_NAME);
        return HANDLE::invalid();
    };
    if key.chars().count() >= 260 {
        set_last_error(ERROR_FILENAME_EXCED_RANGE);
        return HANDLE::invalid();
    }
    let slot = Arc::new(Mutex::new(Slot {
        max_msg,
        timeout,
        ..Default::default()
    }));
    let taken = names(|n| {
        if n.contains_key(&key) {
            return true;
        }
        n.insert(key.clone(), slot.clone());
        false
    });
    if taken {
        set_last_error(ERROR_ALREADY_EXISTS);
        return HANDLE::invalid();
    }
    lock().objects.add(Object::Mailslot(MailslotEnd {
        slot,
        server: true,
        name: key,
        refs: 1,
        write: false,
    }))
}

// Wine: dlls/kernel32/sync.c CreateMailslotA (CreateMailslotW)
#[win32_derive::dllexport]
pub fn CreateMailslotA(
    ctx: &mut Context,
    lpName: Ptr<u8>,
    nMaxMessageSize: u32,
    lReadTimeout: u32,
    _lpSecurityAttributes: u32,
) -> HANDLE {
    let name = (lpName.addr != 0).then(|| ctx.memory.read_str(lpName.addr).to_string());
    create(name, nMaxMessageSize, lReadTimeout)
}

// Wine: dlls/kernel32/sync.c CreateMailslotW
#[win32_derive::dllexport]
pub fn CreateMailslotW(
    ctx: &mut Context,
    lpName: Ptr<u16>,
    nMaxMessageSize: u32,
    lReadTimeout: u32,
    _lpSecurityAttributes: u32,
) -> HANDLE {
    let name = (lpName.addr != 0).then(|| ctx.memory.read_wstr(lpName.addr).to_string_lossy());
    create(name, nMaxMessageSize, lReadTimeout)
}

/// CreateFile of a mailslot name: Some(handle) when `name` is one. A client of a live local
/// mailslot (any sharing: Vista and later let several clients open, as Wine's tests accept;
/// writing needs write access), else ERROR_FILE_NOT_FOUND. `\\.\`, `\\*\` (the primary
/// domain: a broadcast, which this machine receives too) and `\\<this computer>\` all name
/// this machine's mailslots.
pub(crate) fn open_client(name: &str, access: u32) -> Option<HANDLE> {
    let n = name.replace('/', "\\").to_ascii_uppercase();
    // \\<host>\mailslot\...: the second component names it a mailslot.
    let mut parts = n.strip_prefix(r"\\")?.split('\\');
    let host = parts.next()?;
    if parts.next() != Some("MAILSLOT") {
        return None;
    }
    let local = match host {
        "." | "THESEUS" => Some(n.clone()), // GetComputerNameA's name
        "*" => {
            crate::faked::faked!(
                "kernel32",
                "CreateFile: a \\\\*\\mailslot\\ client reaches only this machine's mailslot (no other machines)"
            );
            Some(n.clone())
        }
        _ => None,
    };
    let Some(key) = local.and_then(|n| {
        let rest = n.splitn(4, '\\').nth(3).unwrap_or("");
        mailslot_name(&format!(r"\\.\{rest}"))
    }) else {
        crate::faked::faked!(
            "kernel32",
            "CreateFile: mailslots of other machines or domains (\\\\<host>\\mailslot\\...) are unreachable"
        );
        set_last_error(2); // ERROR_FILE_NOT_FOUND
        return Some(HANDLE::invalid());
    };
    let Some(slot) = names(|n| n.get(&key).cloned()) else {
        set_last_error(2); // ERROR_FILE_NOT_FOUND
        return Some(HANDLE::invalid());
    };
    Some(lock().objects.add(Object::Mailslot(MailslotEnd {
        slot,
        server: false,
        name: key,
        refs: 1,
        write: super::file::access_grants(access, true),
    })))
}

/// The host time a read waiting `timeout` ms from `now` gives up at (None: no limit).
pub(crate) fn read_deadline(now: u32, timeout: u32) -> Option<u32> {
    // Host time is a wrapping u32 of ms compared by signed difference, so a deadline 2^31 ms
    // (24.8 days) or more away can't be told from a past one: those wait with no limit.
    if timeout >= 0x8000_0000 && timeout != MAILSLOT_WAIT_FOREVER {
        crate::faked::faked!(
            "kernel32",
            "ReadFile: a mailslot read timeout of 24.8 days or more waits with no limit"
        );
    }
    (timeout < 0x8000_0000).then(|| now.wrapping_add(timeout))
}

/// ReadFile on a mailslot handle: Some(result) when `h` is one. The oldest message whole,
/// waiting up to the read timeout while there's none (then ERROR_SEM_TIMEOUT); a message larger
/// than the buffer stays queued (ERROR_INSUFFICIENT_BUFFER); a client can't read
/// (ERROR_ACCESS_DENIED).
// Wine: server/mailslot.c mailslot_queue_async (read timeout -> STATUS_IO_TIMEOUT),
// mailslot message reads (STATUS_BUFFER_TOO_SMALL)
pub(crate) fn mailslot_read(
    ctx: &mut Context,
    h: HANDLE,
    buf: u32,
    n: u32,
    read: u32,
) -> Option<Option<u32>> {
    let (slot, server) = end(h)?;
    if !server {
        set_last_error(ERROR_ACCESS_DENIED);
        return Some(None);
    }
    let timeout = guard(&slot).timeout;
    let deadline = read_deadline(host::host().time(), timeout);
    let got = crate::gil::wait_until(
        deadline,
        || {
            let s = guard(&slot);
            let len = s.msgs.front()?.len();
            if len > n as usize {
                return Some(Err(ERROR_INSUFFICIENT_BUFFER));
            }
            // A copy: the message leaves the queue only once it is in the buffer.
            s.msgs.front().cloned().map(Ok)
        },
        || None,
    );
    let msg = match got {
        Some(Ok(msg)) => msg,
        Some(Err(e)) => {
            set_last_error(e);
            return Some(None);
        }
        None => {
            set_last_error(ERROR_SEM_TIMEOUT);
            return Some(None);
        }
    };
    if !crate::guest::write_bytes(&mut ctx.memory, buf, &msg) {
        crate::guest::bad_pointer("ReadFile", buf);
        return Some(None);
    }
    guard(&slot).msgs.pop_front();
    if read != 0 {
        ctx.memory.write::<u32>(read, msg.len() as u32);
    }
    Some(Some(msg.len() as u32))
}

/// WriteFile on a mailslot handle: Some(result) when `h` is one. A client queues one message
/// (zero bytes too); the mailslot itself can't write (ERROR_ACCESS_DENIED).
// Wine: server/mailslot.c mail_writer (writes go to the mailslot's queue)
pub(crate) fn mailslot_write(
    ctx: &mut Context,
    h: HANDLE,
    buf: u32,
    n: u32,
    written: u32,
) -> Option<Option<u32>> {
    let (slot, server, may_write) = end_access(h)?;
    if written != 0 {
        ctx.memory.write::<u32>(written, 0);
    }
    if server || !may_write {
        set_last_error(ERROR_ACCESS_DENIED);
        return Some(None);
    }
    let Some(bytes) = crate::guest::bytes(&ctx.memory, buf, n as usize).map(|b| b.to_vec()) else {
        crate::guest::bad_pointer("WriteFile", buf);
        return Some(None);
    };
    {
        let mut s = guard(&slot);
        if s.max_msg != 0 && n > s.max_msg {
            crate::faked::faked!(
                "kernel32",
                "WriteFile: a mailslot message over its maximum size is queued whole"
            );
        }
        s.msgs.push_back(bytes);
    }
    crate::gil::signal();
    if written != 0 {
        ctx.memory.write::<u32>(written, n);
    }
    Some(Some(n))
}

/// GetMailslotInfo: the maximum message size, the next message's size (MAILSLOT_NO_MESSAGE
/// when none), the message count and the read timeout, each where asked. Only the mailslot
/// handle answers: anything else is ERROR_INVALID_HANDLE (Wine: NtQueryInformationFile's
/// STATUS_OBJECT_TYPE_MISMATCH / STATUS_INVALID_HANDLE).
// Wine: dlls/kernel32/sync.c GetMailslotInfo
#[win32_derive::dllexport]
pub fn GetMailslotInfo(
    ctx: &mut Context,
    hMailslot: HANDLE,
    lpMaxMessageSize: u32,
    lpNextSize: u32,
    lpMessageCount: u32,
    lpReadTimeout: u32,
) -> bool {
    let Some((slot, true)) = end(hMailslot) else {
        set_last_error(ERROR_INVALID_HANDLE);
        return false;
    };
    let (max, next, count, timeout) = {
        let s = guard(&slot);
        let next = s
            .msgs
            .front()
            .map_or(MAILSLOT_NO_MESSAGE, |m| m.len() as u32);
        (s.max_msg, next, s.msgs.len() as u32, s.timeout)
    };
    for (p, v) in [
        (lpMaxMessageSize, max),
        (lpNextSize, next),
        (lpMessageCount, count),
        (lpReadTimeout, timeout),
    ] {
        if p != 0 {
            ctx.memory.write::<u32>(p, v);
        }
    }
    true
}

/// SetMailslotInfo: the mailslot's read timeout (ms, or MAILSLOT_WAIT_FOREVER).
// Wine: dlls/kernel32/sync.c SetMailslotInfo
#[win32_derive::dllexport]
pub fn SetMailslotInfo(_ctx: &mut Context, hMailslot: HANDLE, lReadTimeout: u32) -> bool {
    let Some((slot, true)) = end(hMailslot) else {
        set_last_error(ERROR_INVALID_HANDLE);
        return false;
    };
    guard(&slot).timeout = lReadTimeout;
    true
}
