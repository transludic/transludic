//! Requests between a parent and its child processes (issue 1906; the channel issue 1463's
//! cross-process window messages are to use too). A child (child.rs) is another host process
//! with its own guest memory and kernel32 state, so what one process does in another's address
//! space (NtAllocateVirtualMemory / NtFreeVirtualMemory on a child's process handle) is a
//! request to it, answered there.
//!
//! The channel: a socket pair made at CreateProcess, the child's end passed down as an inherited
//! descriptor (THESEUS_XPROC_FD). Each end has a host reader thread: requests are answered on it,
//! replies are matched to the waiting caller by id, in either direction. In the child the reader
//! is a plain host thread, not a guest thread: it takes no turn (gil), so it answers while the
//! child's threads are blocked (the child of sync.c test_apc_deadlock sleeps alertably for good)
//! or suspended, as Windows' kernel does the work of another process's VirtualAllocEx. It
//! touches only state behind locks of its own (the guest memory's mappings, vprot's regions)
//! and the new pages.
//!
//! Frames: kind, id, payload length in u32 words, then the words (little-endian). A reply has
//! the REPLY bit set in its kind. A request handler must not call back over the same link (its
//! reader is the one that would deliver the reply).
//!
//! Only natively (unix): elsewhere CreateProcess runs no children.

use runtime::Context;

/// The variable naming the child's end of the channel (a descriptor number).
pub const FD_VAR: &str = "THESEUS_XPROC_FD";

/// Request kinds.
pub(crate) const VM_ALLOC: u32 = 1;
pub(crate) const VM_FREE: u32 = 2;
/// A message posted to a window of the receiving process (issue 1463): hwnd, msg, wParam,
/// lParam; the reply is [1] if the window's number is the receiver's, else [0].
pub(crate) const POST: u32 = 3;
/// A message sent to a window of the receiving process: as POST; the reply is [1, result] once
/// the receiver's message loop has run the window procedure, or [0] at once if not its window.
pub(crate) const SEND: u32 = 4;
/// A message sent to a window of the receiving process without waiting for its result
/// (SendNotifyMessage): as POST; the reply is [1] once queued for the receiver's message loop.
pub(crate) const NOTIFY: u32 = 5;
/// Query whether a peer process owns a named Event: [byte_len, packed_utf8_words...];
/// reply is [1, manual_reset, signaled] if owned here (and subscribes the caller), else [0].
pub(crate) const EVENT_QUERY: u32 = 6;
/// Client -> Owner one-way named Event op: [op (1=set, 2=reset, 3=pulse), byte_len,
/// packed_utf8_words...].
pub(crate) const EVENT_OP: u32 = 7;
/// Owner -> Subscriber one-way named Event notification: [op (1=set, 2=reset, 3=pulse),
/// byte_len, packed_utf8_words...].
pub(crate) const EVENT_NOTIFY: u32 = 8;
/// Client -> Owner atomic consume of a shared auto-reset Event: [byte_len, packed_utf8_words...];
/// reply is [1] if this caller won the signal, else [0].
pub(crate) const EVENT_CONSUME: u32 = 9;
/// The REPLY bit of a frame's kind.
const REPLY: u32 = 0x8000_0000;
/// One-way frame bit: handler runs without sending a reply (no reply-table entry or wait).
const ONEWAY: u32 = 0x4000_0000;
/// Payloads are small: a longer frame is a broken stream.
const MAX_WORDS: u32 = 0x4000;

pub(crate) const STATUS_SUCCESS: u32 = 0;
const STATUS_UNSUCCESSFUL: u32 = 0xc000_0001;
const STATUS_ACCESS_VIOLATION: u32 = 0xc000_0005;
const STATUS_ACCESS_DENIED: u32 = 0xc000_0022;
const STATUS_INVALID_HANDLE: u32 = 0xc000_0008;
const STATUS_INVALID_PARAMETER: u32 = 0xc000_000d;
const STATUS_NO_MEMORY: u32 = 0xc000_0017;
const STATUS_CONFLICTING_ADDRESSES: u32 = 0xc000_0018;
const STATUS_NOT_MAPPED_VIEW: u32 = 0xc000_0019;
const STATUS_ALREADY_COMMITTED: u32 = 0xc000_0021;
const STATUS_OBJECT_TYPE_MISMATCH: u32 = 0xc000_0024;
const STATUS_FREE_VM_NOT_AT_BASE: u32 = 0xc000_009f;
const STATUS_MEMORY_NOT_ALLOCATED: u32 = 0xc000_00a0;
const STATUS_NOT_SUPPORTED: u32 = 0xc000_00bb;
const STATUS_INVALID_PARAMETER_3: u32 = 0xc000_00f1;
const STATUS_PROCESS_IS_TERMINATING: u32 = 0xc000_010a;

const MEM_RESERVE: u32 = 0x2000;
const MEM_DECOMMIT: u32 = 0x4000;
const MEM_RELEASE: u32 = 0x8000;
const PAGE: u64 = 0x1000;

/// NtCurrentProcess() (GetCurrentProcess's pseudo-handle).
const CURRENT_PROCESS: u32 = 0xffff_ffff;

// ---- the channel

#[cfg(unix)]
pub(crate) use link::{Link, Pending, prepare};

#[cfg(not(unix))]
pub(crate) struct Pending;

#[cfg(not(unix))]
impl Pending {
    pub(crate) fn spawned(self, _pid: u32) {}
}

/// No channel without unix sockets: the child (there are none on the web) gets nothing.
#[cfg(not(unix))]
pub(crate) fn prepare(_cmd: &mut std::process::Command) -> Option<Pending> {
    None
}

#[cfg(unix)]
mod link {
    use std::collections::HashMap;
    use std::io::{Read, Write};
    use std::os::fd::AsRawFd;
    use std::os::unix::net::UnixStream;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use std::sync::{Arc, Condvar, Mutex};

    /// Fast-path flag: true once any parent or child link has been started in this process.
    static HAS_LINKS: AtomicBool = AtomicBool::new(false);

    pub(crate) fn has_links() -> bool {
        HAS_LINKS.load(Ordering::Acquire)
    }

    /// What a request is answered with: (kind, words) -> reply words.
    pub(crate) type Handler = Box<dyn Fn(u32, &[u32]) -> Vec<u32> + Send>;
    /// What a peer-aware request is answered with: (peer_link, kind, words) -> reply words.
    pub(crate) type PeerHandler = Box<dyn Fn(&Arc<Link>, u32, &[u32]) -> Vec<u32> + Send>;

    struct Replies {
        got: HashMap<u32, Vec<u32>>,
        /// The other end is gone (end of stream): no more replies.
        closed: bool,
    }

    /// One end of a channel.
    pub(crate) struct Link {
        /// None once the other end is gone (the descriptor closed with it).
        out: Mutex<Option<UnixStream>>,
        replies: Mutex<Replies>,
        arrived: Condvar,
        next_id: AtomicU32,
    }

    impl Link {
        /// Serve `stream`: a reader thread named `name` answers requests with `handler` and
        /// hands replies to `call`.
        pub(crate) fn start(
            stream: UnixStream,
            name: &str,
            handler: Handler,
        ) -> std::io::Result<Arc<Link>> {
            Self::start_with_peer(
                stream,
                name,
                Box::new(move |_, kind, words| handler(kind, words)),
            )
        }

        /// Serve `stream` with a handler that also receives the receiving `Arc<Link>`.
        pub(crate) fn start_with_peer(
            stream: UnixStream,
            name: &str,
            handler: PeerHandler,
        ) -> std::io::Result<Arc<Link>> {
            let reader = stream.try_clone()?;
            let link = Arc::new(Link {
                out: Mutex::new(Some(stream)),
                replies: Mutex::new(Replies {
                    got: HashMap::new(),
                    closed: false,
                }),
                arrived: Condvar::new(),
                next_id: AtomicU32::new(1),
            });
            let serving = link.clone();
            std::thread::Builder::new()
                .name(name.into())
                .spawn(move || Link::read_loop(&serving, reader, handler))?;
            Ok(link)
        }

        fn read_loop(self: &Arc<Self>, mut reader: UnixStream, handler: PeerHandler) {
            while let Some((kind, id, words)) = read_frame(&mut reader) {
                if kind & super::REPLY != 0 {
                    let mut r = self.replies.lock().unwrap_or_else(|e| e.into_inner());
                    r.got.insert(id, words);
                    self.arrived.notify_all();
                } else if kind == super::SEND && super::accepts(&words) {
                    // Answered by the message loop that runs it (reply).
                    super::queue_send(self.clone(), id, &words);
                } else if kind & super::ONEWAY != 0 {
                    let req_kind = kind & !super::ONEWAY;
                    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        handler(self, req_kind, &words)
                    }));
                } else {
                    // A handler that panics still answers (STATUS_UNSUCCESSFUL): the caller
                    // would otherwise wait for good. (A lock it held is poisoned: kernel32's
                    // mappings() then panics in every later request, each answered so too.)
                    let reply = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        handler(self, kind, &words)
                    }))
                    .unwrap_or_else(|_| {
                        log::warn!("xproc: request {kind} panicked");
                        vec![super::STATUS_UNSUCCESSFUL]
                    });
                    if let Err(e) = self.send(kind | super::REPLY, id, &reply) {
                        log::warn!("xproc: reply lost: {e}");
                        break;
                    }
                }
            }
            {
                let mut r = self.replies.lock().unwrap_or_else(|e| e.into_inner());
                r.closed = true;
                self.arrived.notify_all();
            }
            // The other end sees the end of the stream (its callers get None, not a hang), and
            // our descriptor closes now rather than with the last reference.
            let _ = reader.shutdown(std::net::Shutdown::Both);
            drop(self.out.lock().unwrap_or_else(|e| e.into_inner()).take());
        }

        /// Answer request `kind` `id` (one queued for later: SEND).
        pub(crate) fn reply(&self, kind: u32, id: u32, words: &[u32]) {
            if let Err(e) = self.send(kind | super::REPLY, id, words) {
                log::info!("xproc: reply to request {kind} lost: {e}");
            }
        }

        /// The other end is gone.
        pub(crate) fn is_closed(&self) -> bool {
            self.replies
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .closed
        }

        fn send(&self, kind: u32, id: u32, words: &[u32]) -> std::io::Result<()> {
            let n = u32::try_from(words.len()).unwrap_or(u32::MAX);
            let mut buf = Vec::with_capacity(words.len().saturating_add(3).saturating_mul(4));
            for w in [kind, id, n].iter().chain(words) {
                buf.extend_from_slice(&w.to_le_bytes());
            }
            match self.out.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
                Some(out) => out.write_all(&buf),
                None => Err(std::io::ErrorKind::NotConnected.into()),
            }
        }

        /// Send a one-way notification frame without waiting for a reply or stalling on a
        /// frozen peer whose socket buffer is full (C33).
        pub(crate) fn send_oneway(&self, kind: u32, words: &[u32]) {
            let n = u32::try_from(words.len()).unwrap_or(u32::MAX);
            let mut buf = Vec::with_capacity(words.len().saturating_add(3).saturating_mul(4));
            for w in [kind | super::ONEWAY, 0, n].iter().chain(words) {
                buf.extend_from_slice(&w.to_le_bytes());
            }
            let mut guard = self.out.lock().unwrap_or_else(|e| e.into_inner());
            let Some(out) = guard.as_mut() else {
                return;
            };
            #[cfg(target_os = "linux")]
            let flags = libc::MSG_DONTWAIT | libc::MSG_NOSIGNAL;
            #[cfg(not(target_os = "linux"))]
            let flags = libc::MSG_DONTWAIT;
            // SAFETY: valid fd held under mutex, valid slice pointer and length.
            let sent =
                unsafe { libc::send(out.as_raw_fd(), buf.as_ptr().cast(), buf.len(), flags) };
            if sent < 0 {
                return;
            }
            let sent = sent as usize;
            if sent > 0 && sent < buf.len() {
                // Keep stream framing intact if a partial write occurred, with a short timeout.
                let _ = out.set_write_timeout(Some(std::time::Duration::from_millis(5)));
                let ok = buf
                    .get(sent..)
                    .is_some_and(|rest| out.write_all(rest).is_ok());
                let _ = out.set_write_timeout(None);
                if !ok {
                    *guard = None;
                }
            }
        }

        /// Send request `kind` and wait for its reply: None if the other end is gone.
        pub(crate) fn call(&self, kind: u32, words: &[u32]) -> Option<Vec<u32>> {
            let id = self.request(kind, words)?;
            loop {
                match self.wait_reply(id, None) {
                    Reply::Got(v) => return Some(v),
                    Reply::Closed => return None,
                    Reply::Pending => {}
                }
            }
        }

        /// Send request `kind`: its id, for wait_reply; None if not sent.
        pub(crate) fn request(&self, kind: u32, words: &[u32]) -> Option<u32> {
            let id = self.next_id.fetch_add(1, Ordering::Relaxed);
            if let Err(e) = self.send(kind, id, words) {
                log::info!("xproc: request {kind} not sent: {e}");
                return None;
            }
            Some(id)
        }

        /// Wait for request `id`'s reply, at most `limit` (None: until it comes or the other
        /// end is gone).
        pub(crate) fn wait_reply(&self, id: u32, limit: Option<std::time::Duration>) -> Reply {
            // (A limit past the clock's range: no limit.)
            let end = limit.and_then(|d| std::time::Instant::now().checked_add(d));
            let mut r = self.replies.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if let Some(v) = r.got.remove(&id) {
                    return Reply::Got(v);
                }
                if r.closed {
                    return Reply::Closed;
                }
                match end {
                    None => r = self.arrived.wait(r).unwrap_or_else(|e| e.into_inner()),
                    Some(end) => {
                        let left = end.saturating_duration_since(std::time::Instant::now());
                        if left.is_zero() {
                            return Reply::Pending;
                        }
                        r = self
                            .arrived
                            .wait_timeout(r, left)
                            .map_or_else(|e| e.into_inner().0, |(g, _)| g);
                    }
                }
            }
        }
    }

    /// What wait_reply found.
    pub(crate) enum Reply {
        Got(Vec<u32>),
        /// The other end is gone.
        Closed,
        /// Not yet (the wait's limit passed).
        Pending,
    }

    /// The next frame, or None at the end of the stream (or a broken one).
    fn read_frame(r: &mut impl Read) -> Option<(u32, u32, Vec<u32>)> {
        let mut word = || -> Option<u32> {
            let mut b = [0u8; 4];
            r.read_exact(&mut b).ok()?;
            Some(u32::from_le_bytes(b))
        };
        let kind = word()?;
        let id = word()?;
        let n = word()?;
        if n > super::MAX_WORDS {
            log::warn!("xproc: frame of {n} words: closing the channel");
            return None;
        }
        let words = (0..n).map(|_| word()).collect::<Option<Vec<u32>>>()?;
        Some((kind, id, words))
    }

    /// The parent's links, by child process id.
    static CHILDREN: Mutex<Vec<(u32, Arc<Link>)>> = Mutex::new(Vec::new());
    /// The child's link to its parent.
    ///
    /// NOTE (not handled): a child that never reaches init_process (serve_parent) leaves the
    /// parent's requests unanswered until it exits (then the end of stream answers them).
    static PARENT: std::sync::OnceLock<Arc<Link>> = std::sync::OnceLock::new();

    /// A test child lives until TerminateProcess, or EOF if its parent failed first.
    #[cfg(test)]
    pub(super) fn wait_for_parent_exit() {
        let parent = PARENT.get().expect("no link to test parent");
        let replies = parent.replies.lock().unwrap();
        drop(parent.arrived.wait_while(replies, |r| !r.closed).unwrap());
    }

    /// Every open link of this process: its parent's, then its children's.
    pub(crate) fn all_links() -> Vec<Arc<Link>> {
        let mut v: Vec<Arc<Link>> = PARENT.get().into_iter().cloned().collect();
        v.extend(
            CHILDREN
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .map(|(_, l)| l.clone()),
        );
        v.retain(|l| !l.is_closed());
        v
    }

    /// Subscribers to named events owned by this process: event name -> peer links that opened it.
    static EVENT_SUBSCRIBERS: Mutex<Option<HashMap<String, Vec<Arc<Link>>>>> = Mutex::new(None);
    /// Authoritative owner link for named events this process opened as a client.
    static EVENT_OWNERS: Mutex<Option<HashMap<String, Arc<Link>>>> = Mutex::new(None);

    pub(crate) fn add_event_subscriber(name: &str, peer: &Arc<Link>) {
        let mut guard = EVENT_SUBSCRIBERS.lock().unwrap_or_else(|e| e.into_inner());
        let map = guard.get_or_insert_with(HashMap::new);
        let list = map.entry(name.to_string()).or_default();
        list.retain(|l| !l.is_closed());
        if !list.iter().any(|l| Arc::ptr_eq(l, peer)) {
            list.push(peer.clone());
        }
    }

    pub(crate) fn event_subscribers(name: &str) -> Vec<Arc<Link>> {
        let mut guard = EVENT_SUBSCRIBERS.lock().unwrap_or_else(|e| e.into_inner());
        let Some(map) = guard.as_mut() else {
            return Vec::new();
        };
        let Some(list) = map.get_mut(name) else {
            return Vec::new();
        };
        list.retain(|l| !l.is_closed());
        list.clone()
    }

    pub(crate) fn remove_event_subscribers(name: &str) {
        let mut guard = EVENT_SUBSCRIBERS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(map) = guard.as_mut() {
            map.remove(name);
        }
    }

    pub(crate) fn set_event_owner(name: &str, owner: Arc<Link>) {
        let mut guard = EVENT_OWNERS.lock().unwrap_or_else(|e| e.into_inner());
        guard
            .get_or_insert_with(HashMap::new)
            .insert(name.to_string(), owner);
    }

    pub(crate) fn get_event_owner(name: &str) -> Option<Arc<Link>> {
        let mut guard = EVENT_OWNERS.lock().unwrap_or_else(|e| e.into_inner());
        let map = guard.as_mut()?;
        match map.get(name) {
            Some(l) if !l.is_closed() => Some(l.clone()),
            Some(_) => {
                map.remove(name);
                None
            }
            None => None,
        }
    }

    pub(crate) fn remove_event_owner(name: &str) {
        let mut guard = EVENT_OWNERS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(map) = guard.as_mut() {
            map.remove(name);
        }
    }

    /// Messages other processes sent to this one's windows, with the link and request id to
    /// answer them on (None: SendNotifyMessage's, answered when queued).
    pub(crate) type Sent = ([u32; 4], Option<(Arc<Link>, u32)>);
    pub(crate) static SENDS: Mutex<Vec<Sent>> = Mutex::new(Vec::new());

    /// The link to child process `pid`, if it has one.
    pub(crate) fn child_link(pid: u32) -> Option<Arc<Link>> {
        CHILDREN
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .find(|(p, _)| *p == pid)
            .map(|(_, l)| l.clone())
    }

    /// A channel for a child about to be spawned: its end goes down by descriptor.
    pub(crate) struct Pending {
        ours: UnixStream,
        theirs: UnixStream,
    }

    /// Make the channel for the child `cmd` will start: its end's descriptor survives the exec
    /// (only in that child) and is named by FD_VAR. None (and no variable) if no socket pair.
    pub(crate) fn prepare(cmd: &mut std::process::Command) -> Option<Pending> {
        use std::os::fd::AsRawFd;
        use std::os::unix::process::CommandExt;
        // (Never a stale number from this process's own parent.)
        cmd.env_remove(super::FD_VAR);
        let (ours, theirs) = UnixStream::pair()
            .map_err(|e| log::warn!("xproc: no channel for the child: {e}"))
            .ok()?;
        let fd = theirs.as_raw_fd();
        cmd.env(super::FD_VAR, fd.to_string());
        // SAFETY: runs in the forked child before exec, and only calls fcntl (async-signal-safe):
        // the descriptor, close-on-exec like all of std's, is kept open across this exec.
        unsafe {
            cmd.pre_exec(move || {
                if libc::fcntl(fd, libc::F_SETFD, 0) == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        Some(Pending { ours, theirs })
    }

    impl Pending {
        /// The child started as process `pid`: serve our end.
        pub(crate) fn spawned(self, pid: u32) {
            // The child's end is the child's alone now (its EOF tells us it is gone).
            drop(self.theirs);
            let handler: PeerHandler = Box::new(|peer, kind, words| match kind {
                super::POST => super::receive_post(words),
                super::NOTIFY => super::receive_notify(words),
                super::EVENT_QUERY => super::receive_event_query(peer, words),
                super::EVENT_OP => super::receive_event_op(words),
                super::EVENT_NOTIFY => super::receive_event_notify(words),
                super::EVENT_CONSUME => super::receive_event_consume(words),
                // Not this process's window (see read_loop).
                super::SEND => vec![0],
                _ => {
                    log::info!("xproc: request {kind} from a child: not handled");
                    vec![super::STATUS_NOT_SUPPORTED]
                }
            });
            match Link::start_with_peer(self.ours, &format!("xproc child {pid:#x}"), handler) {
                Ok(link) => {
                    let mut c = CHILDREN.lock().unwrap_or_else(|e| e.into_inner());
                    // Children that have exited go (their links closed at the end of stream).
                    c.retain(|(p, l)| *p != pid && !l.is_closed());
                    c.push((pid, link));
                    HAS_LINKS.store(true, Ordering::Release);
                }
                Err(e) => log::warn!("xproc: child {pid:#x}: no reader: {e}"),
            }
        }
    }

    /// In a child (FD_VAR set): serve the parent's requests from a host thread, on the guest
    /// memory `ctx` uses. Once; nothing without the variable.
    pub(crate) fn serve_parent(ctx: &mut runtime::Context) {
        use std::os::fd::FromRawFd;
        let Some(fd) = host::env_var(super::FD_VAR).and_then(|v| v.parse::<i32>().ok()) else {
            return;
        };
        if fd < 0 || PARENT.get().is_some() {
            return;
        }
        // Close-on-exec again: this process's own children get channels of their own.
        // SAFETY: fcntl on a descriptor number; an invalid one only fails (EBADF).
        if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } == -1 {
            log::warn!(
                "xproc: {}={fd}: {}",
                super::FD_VAR,
                std::io::Error::last_os_error()
            );
            return;
        }
        // SAFETY: the descriptor is open (fcntl succeeded), is the socket our parent passed
        // (prepare), and nothing else in this process owns it.
        let stream = unsafe { UnixStream::from_raw_fd(fd) };
        // A context of the service's own on the shared guest memory (see Memory about sharing
        // it between threads), for the builtins the requests run.
        let vm = Mutex::new(Box::new(runtime::Context::new(
            runtime::CPU::default(),
            0,
            0,
            ctx.memory.unsafe_clone(),
            &[],
            &[],
        )));
        let handler: PeerHandler = Box::new(move |peer, kind, words| {
            let mut ctx = vm.lock().unwrap_or_else(|e| e.into_inner());
            super::serve(&mut ctx, peer, kind, words)
        });
        match Link::start_with_peer(stream, "xproc parent", handler) {
            Ok(link) => {
                let _ = PARENT.set(link);
                HAS_LINKS.store(true, Ordering::Release);
            }
            Err(e) => log::warn!("xproc: no service for the parent: {e}"),
        }
    }
}

/// Keep a test child alive without an independent wall-clock lifetime (issue 2385).
#[cfg(test)]
pub(super) fn wait_for_parent_exit() -> ! {
    #[cfg(unix)]
    link::wait_for_parent_exit();
    std::process::exit(3)
}

/// In a child: serve the parent's requests (see `link::serve_parent`).
pub(crate) fn serve_parent(ctx: &mut Context) {
    #[cfg(unix)]
    link::serve_parent(ctx);
    #[cfg(not(unix))]
    let _ = ctx;
}

/// A request from the parent, run in this process: the reply's words.
#[cfg(unix)]
fn serve(ctx: &mut Context, peer: &std::sync::Arc<Link>, kind: u32, words: &[u32]) -> Vec<u32> {
    let w = |i: usize| words.get(i).copied().unwrap_or(0);
    match kind {
        VM_ALLOC => alloc_local(ctx, w(0), w(1), w(2), w(3), w(4)).to_vec(),
        VM_FREE => free_local(ctx, w(0), w(1), w(2)).to_vec(),
        POST => receive_post(words),
        NOTIFY => receive_notify(words),
        EVENT_QUERY => receive_event_query(peer, words),
        EVENT_OP => receive_event_op(words),
        EVENT_NOTIFY => receive_event_notify(words),
        EVENT_CONSUME => receive_event_consume(words),
        // Not this process's window (see read_loop).
        SEND => vec![0],
        _ => {
            log::info!("xproc: request kind {kind} from the parent: not handled");
            vec![STATUS_NOT_SUPPORTED]
        }
    }
}

// ---- virtual memory

/// The NTSTATUS for VirtualAlloc's Win32 error (the inverse of Wine's dlls/ntdll/error.h rows
/// NtAllocateVirtualMemory's statuses map to).
fn alloc_status(error: u32) -> u32 {
    match error {
        87 => STATUS_INVALID_PARAMETER,      // ERROR_INVALID_PARAMETER
        8 => STATUS_NO_MEMORY,               // ERROR_NOT_ENOUGH_MEMORY
        487 => STATUS_CONFLICTING_ADDRESSES, // ERROR_INVALID_ADDRESS
        5 => STATUS_ALREADY_COMMITTED,       // ERROR_ACCESS_DENIED (a commit in a file view)
        _ => STATUS_UNSUCCESSFUL,
    }
}

/// NtAllocateVirtualMemory in this process: (status, base, size). The base is the allocation's
/// (a reservation's 64 KiB boundary, a commit's page), the size the pages from there through
/// the last byte asked for. A new allocation (no base) with `zero_bits` ends at or below
/// 0xffffffff >> zero_bits. The thread's last error is left as it was (Nt* never set it).
pub(crate) fn alloc_local(
    ctx: &mut Context,
    base: u32,
    size: u32,
    ty: u32,
    prot: u32,
    zero_bits: u32,
) -> [u32; 3] {
    let saved = super::last_error();
    let r = alloc_here(ctx, base, size, ty, prot, zero_bits);
    super::restore_last_error(saved);
    r
}

// provenance: wine-informed dlls/ntdll/unix/virtual.c NtAllocateVirtualMemory (its statuses and
// the order of its checks; our own structure over VirtualAlloc)
// Wine: dlls/ntdll/unix/virtual.c NtAllocateVirtualMemory (type mask, size 0, the zero_bits
// limit only without a base: get_zero_bits_limit) and allocate_virtual_memory (the rounded base
// and size; STATUS_NO_MEMORY when nothing fits under the limit); the allocation is
// VirtualAlloc's.
fn alloc_here(
    ctx: &mut Context,
    base: u32,
    size: u32,
    ty: u32,
    prot: u32,
    zero_bits: u32,
) -> [u32; 3] {
    const TYPE_MASK: u32 = 0x1000 // MEM_COMMIT
        | 0x2000 // MEM_RESERVE
        | 0x8_0000 // MEM_RESET
        | 0x10_0000 // MEM_TOP_DOWN
        | 0x40_0000 // MEM_PHYSICAL
        | 0x2000_0000 // MEM_LARGE_PAGES
        | 0x20_0000; // MEM_WRITE_WATCH
    if size == 0 || ty & !TYPE_MASK != 0 {
        return [STATUS_INVALID_PARAMETER, base, size];
    }
    super::set_last_error(0);
    // A new reservation at an address must be free there (map_view's
    // STATUS_CONFLICTING_ADDRESSES, from VirtualAlloc's ERROR_INVALID_ADDRESS), checked under
    // the lock that makes it; a commit there is VirtualAlloc's.
    let new_only = base != 0 && ty & MEM_RESERVE != 0;
    let got = super::virtual_alloc_ex(ctx, crate::Ptr::new(base), size, ty, prot, new_only);
    if got == 0 {
        return [alloc_status(super::last_error()), base, size];
    }
    // A commit inside a reservation answers the address itself: its page.
    let got = if base != 0 && got == base {
        got & !0xfff
    } else {
        got
    };
    let from = if base != 0 { base } else { got };
    let end = (u64::from(from)
        .saturating_add(u64::from(size))
        .saturating_add(PAGE - 1))
        & !(PAGE - 1);
    let n = u32::try_from(end.saturating_sub(u64::from(got))).unwrap_or(u32::MAX);
    // VirtualAlloc takes the lowest free range that fits, so one past the limit means none
    // under it fits either: STATUS_NO_MEMORY, as allocate_virtual_memory's search under it.
    // (zero_bits > 21 was refused before; 0 is no limit.)
    if base == 0 && zero_bits != 0 {
        let limit = 0xffff_ffffu64 >> zero_bits.min(31);
        if u64::from(got)
            .saturating_add(u64::from(n))
            .saturating_sub(1)
            > limit
        {
            let _ = super::VirtualFree(ctx, crate::Ptr::new(got), 0, MEM_RELEASE);
            return [STATUS_NO_MEMORY, base, size];
        }
    }
    [STATUS_SUCCESS, got, n]
}

/// NtFreeVirtualMemory in this process: (status, base, size). The thread's last error is left
/// as it was.
pub(crate) fn free_local(ctx: &mut Context, addr: u32, size: u32, ty: u32) -> [u32; 3] {
    let saved = super::last_error();
    let r = free_here(ctx, addr, size, ty);
    super::restore_last_error(saved);
    r
}

// provenance: wine-informed dlls/ntdll/unix/virtual.c NtFreeVirtualMemory (its statuses and
// the order of its checks; our own structure over VirtualFree)
// Wine: dlls/ntdll/unix/virtual.c NtFreeVirtualMemory (the order of its checks: NULL, no view,
// not VirtualAlloc's, MEM_RELEASE of 0 bytes not at the base, the type); the freeing is
// VirtualFree's.
fn free_here(ctx: &mut Context, addr: u32, size: u32, ty: u32) -> [u32; 3] {
    let base = addr & !0xfff;
    if base == 0 {
        return [STATUS_INVALID_PARAMETER, addr, size];
    }
    let Some(info) = super::vprot::query(base) else {
        // Not VirtualAlloc's: a mapping of another kind, or nothing.
        let mapped = super::mappings().find(base).is_some();
        let status = if mapped {
            STATUS_INVALID_PARAMETER
        } else {
            STATUS_MEMORY_NOT_ALLOCATED
        };
        return [status, addr, size];
    };
    if size == 0 && base != info.alloc_base {
        return [STATUS_FREE_VM_NOT_AT_BASE, addr, size];
    }
    if ty != MEM_DECOMMIT && ty != MEM_RELEASE {
        return [STATUS_INVALID_PARAMETER, addr, size];
    }
    let whole = alloc_size(info.alloc_base);
    // What goes: the pages from `base` through the last byte; with 0 bytes a release is the
    // whole allocation and a decommit reports 0 (Windows 10 1709 on; earlier the allocation).
    let freed = match (size, ty) {
        (0, MEM_RELEASE) => whole,
        (0, _) => 0,
        _ => {
            let end = (u64::from(addr)
                .saturating_add(u64::from(size))
                .saturating_add(PAGE - 1))
                & !(PAGE - 1);
            u32::try_from(end.saturating_sub(u64::from(base))).unwrap_or(u32::MAX)
        }
    };
    if ty == MEM_RELEASE && size != 0 && (base != info.alloc_base || freed != whole) {
        crate::faked::faked!(
            kind: "differs",
            "ntdll",
            "NtFreeVirtualMemory(MEM_RELEASE) of part of an allocation: VirtualFree releases the whole allocation or nothing"
        );
    }
    super::set_last_error(0);
    // A decommit takes the bytes asked for (from `addr`); a release, or 0 bytes, the base.
    let at = if ty == MEM_DECOMMIT && size != 0 {
        addr
    } else {
        base
    };
    if !super::VirtualFree(ctx, crate::Ptr::new(at), size, ty) {
        let status = match super::last_error() {
            87 => STATUS_INVALID_PARAMETER,
            487 => STATUS_FREE_VM_NOT_AT_BASE,
            _ => STATUS_MEMORY_NOT_ALLOCATED,
        };
        return [status, addr, size];
    }
    [STATUS_SUCCESS, base, freed]
}

/// The size of the VirtualAlloc allocation at `alloc_base`: its regions (vprot::query) up to
/// the next allocation.
fn alloc_size(alloc_base: u32) -> u32 {
    let mut at = alloc_base;
    while let Some(info) = super::vprot::query(at) {
        if info.alloc_base != alloc_base || info.size == 0 {
            break;
        }
        match at.checked_add(info.size) {
            Some(next) => at = next,
            None => break,
        }
    }
    at.wrapping_sub(alloc_base)
}

/// Which process a process handle is: this one, a child (its id), or a status (not a process).
enum Target {
    Own,
    /// A child: its id and state (a suspended one's address space is modelled there).
    Child(
        u32,
        std::sync::Arc<std::sync::Mutex<super::child::ChildState>>,
    ),
    Bad(u32),
}

// provenance: wine-informed server/handle.c get_handle_obj (its statuses)
// Wine: server/handle.c get_handle_obj: a handle (or a pseudo-handle, get_magic_handle: -2 is
// the current thread) of another type is STATUS_OBJECT_TYPE_MISMATCH, no handle
// STATUS_INVALID_HANDLE. This process is the pseudo-handle (DuplicateHandle(GetCurrentProcess())
// gives it back) or a handle OpenProcess(GetCurrentProcessId()) opened (selfproc.rs).
fn target(process: u32) -> Target {
    const CURRENT_THREAD: u32 = 0xffff_fffe; // NtCurrentThread()
    match process {
        CURRENT_PROCESS => return Target::Own,
        CURRENT_THREAD => return Target::Bad(STATUS_OBJECT_TYPE_MISMATCH),
        _ => {}
    }
    // OpenProcess of this process: allocating, freeing and protecting need PROCESS_VM_OPERATION
    // (Wine: server/thread.c queue_apc, APC_VIRTUAL_ALLOC/FREE/PROTECT...).
    if let Some(access) = super::selfproc::granted(process) {
        return if access & super::selfproc::PROCESS_VM_OPERATION != 0 {
            Target::Own
        } else {
            Target::Bad(STATUS_ACCESS_DENIED)
        };
    }
    let state = match super::lock().objects.get(crate::HANDLE::from_raw(process)) {
        Some(super::Object::Process(p)) if !p.thread => p.state.clone(),
        Some(_) => return Target::Bad(STATUS_OBJECT_TYPE_MISMATCH),
        None => return Target::Bad(STATUS_INVALID_HANDLE),
    };
    let mut s = state.lock().unwrap_or_else(|e| e.into_inner());
    if s.exit_code().is_some() {
        return Target::Bad(STATUS_PROCESS_IS_TERMINATING);
    }
    let pid = s.pid;
    drop(s);
    Target::Child(pid, state)
}

/// Request `kind` of child `pid`: its reply's (status, base, size), or the status of no answer
/// (Wine: server_queue_process_apc's, STATUS_PROCESS_IS_TERMINATING for a process gone).
// provenance: wine-informed dlls/ntdll/unix/server.c server_queue_process_apc (its statuses)
fn remote(pid: u32, kind: u32, words: &[u32]) -> [u32; 3] {
    #[cfg(unix)]
    {
        let Some(link) = link::child_link(pid) else {
            crate::faked::faked!(
                "kernel32",
                "NtAllocateVirtualMemory/NtFreeVirtualMemory of a child process with no channel: STATUS_NOT_SUPPORTED"
            );
            return [STATUS_NOT_SUPPORTED, 0, 0];
        };
        // The child may still be starting: other threads run meanwhile.
        let reply = crate::gil::blocking(|| link.call(kind, words));
        match reply {
            Some(r) => [
                r.first().copied().unwrap_or(STATUS_UNSUCCESSFUL),
                r.get(1).copied().unwrap_or(0),
                r.get(2).copied().unwrap_or(0),
            ],
            None => [STATUS_PROCESS_IS_TERMINATING, 0, 0],
        }
    }
    #[cfg(not(unix))]
    {
        let _ = (pid, kind, words);
        [STATUS_NOT_SUPPORTED, 0, 0]
    }
}

/// The u32 at a program's pointer, or None (where Windows faults).
fn read_user(ctx: &Context, at: u32) -> Option<u32> {
    let b = crate::guest::user_bytes(&ctx.memory, at, 4)?;
    Some(u32::from_le_bytes(b.try_into().ok()?))
}

fn write_user(ctx: &mut Context, at: u32, v: u32) {
    let _ = crate::guest::write_user(&mut ctx.memory, at, &v.to_le_bytes());
}

/// ntdll NtAllocateVirtualMemory: in this process or a child's (the request runs there, with
/// its zero_bits).
// provenance: wine-informed dlls/ntdll/unix/virtual.c NtAllocateVirtualMemory
// Wine: dlls/ntdll/unix/virtual.c NtAllocateVirtualMemory (zero_bits checks for a 32-bit
// process, then the other process's APC_VIRTUAL_ALLOC)
pub(crate) fn nt_allocate(
    ctx: &mut Context,
    process: u32,
    base_ptr: u32,
    zero_bits: u32,
    size_ptr: u32,
    ty: u32,
    prot: u32,
) -> u32 {
    let (Some(base), Some(size)) = (read_user(ctx, base_ptr), read_user(ctx, size_ptr)) else {
        return STATUS_ACCESS_VIOLATION;
    };
    let [status, got, n] = allocate(ctx, process, base, size, zero_bits, ty, prot);
    if status == STATUS_SUCCESS {
        write_user(ctx, base_ptr, got);
        write_user(ctx, size_ptr, n);
    }
    status
}

/// NtAllocateVirtualMemory's work, on values: (status, base, size). A CREATE_SUSPENDED child
/// not yet resumed has no host process to ask: its address space is the parent's model of it
/// (child.rs, child_vm.rs) until its first ResumeThread hands the allocations over.
pub(crate) fn allocate(
    ctx: &mut Context,
    process: u32,
    base: u32,
    size: u32,
    zero_bits: u32,
    ty: u32,
    prot: u32,
) -> [u32; 3] {
    if size == 0 {
        return [STATUS_INVALID_PARAMETER, base, size];
    }
    if zero_bits > 21 {
        return [STATUS_INVALID_PARAMETER_3, base, size];
    }
    match target(process) {
        Target::Own => alloc_local(ctx, base, size, ty, prot, zero_bits),
        Target::Child(pid, state) => {
            let modelled = state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .suspended_alloc(base, size, ty, prot, zero_bits);
            modelled.unwrap_or_else(|| remote(pid, VM_ALLOC, &[base, size, ty, prot, zero_bits]))
        }
        Target::Bad(status) => [status, base, size],
    }
}

/// ntdll NtFreeVirtualMemory: in this process or a child's.
// provenance: wine-informed dlls/ntdll/unix/virtual.c NtFreeVirtualMemory
// Wine: dlls/ntdll/unix/virtual.c NtFreeVirtualMemory (the other process's APC_VIRTUAL_FREE)
pub(crate) fn nt_free(
    ctx: &mut Context,
    process: u32,
    base_ptr: u32,
    size_ptr: u32,
    ty: u32,
) -> u32 {
    let (Some(addr), Some(size)) = (read_user(ctx, base_ptr), read_user(ctx, size_ptr)) else {
        return STATUS_ACCESS_VIOLATION;
    };
    let [status, base, n] = free(ctx, process, addr, size, ty);
    if status == STATUS_SUCCESS {
        write_user(ctx, base_ptr, base);
        write_user(ctx, size_ptr, n);
    }
    status
}

/// NtFreeVirtualMemory's work, on values: (status, base, size); a suspended child's in the
/// parent's model of it (see `allocate`).
pub(crate) fn free(ctx: &mut Context, process: u32, addr: u32, size: u32, ty: u32) -> [u32; 3] {
    match target(process) {
        Target::Own => free_local(ctx, addr, size, ty),
        Target::Child(pid, state) => {
            let modelled = state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .suspended_free(addr, size, ty);
            modelled.unwrap_or_else(|| remote(pid, VM_FREE, &[addr, size, ty]))
        }
        Target::Bad(status) => [status, addr, size],
    }
}

/// The Win32 error for one of NtAllocateVirtualMemory's or NtFreeVirtualMemory's statuses
/// (VirtualAllocEx, VirtualFreeEx: kernelbase's set_ntstatus).
// Wine: dlls/ntdll/error.h (the rows of the statuses these return)
pub(crate) fn status_error(status: u32) -> u32 {
    match status {
        STATUS_SUCCESS => 0,
        STATUS_ACCESS_VIOLATION => 998, // ERROR_NOACCESS
        STATUS_INVALID_HANDLE | STATUS_OBJECT_TYPE_MISMATCH => 6, // ERROR_INVALID_HANDLE
        STATUS_NO_MEMORY => 8,          // ERROR_NOT_ENOUGH_MEMORY
        STATUS_CONFLICTING_ADDRESSES
        | STATUS_NOT_MAPPED_VIEW
        | STATUS_FREE_VM_NOT_AT_BASE
        | STATUS_MEMORY_NOT_ALLOCATED => 487, // ERROR_INVALID_ADDRESS
        STATUS_ALREADY_COMMITTED | STATUS_PROCESS_IS_TERMINATING | STATUS_ACCESS_DENIED => 5, // ERROR_ACCESS_DENIED
        STATUS_NOT_SUPPORTED => 50, // ERROR_NOT_SUPPORTED
        STATUS_UNSUCCESSFUL => 31,  // ERROR_GEN_FAILURE
        // STATUS_INVALID_PARAMETER(_3), STATUS_UNABLE_TO_FREE_VM, STATUS_INVALID_PAGE_PROTECTION
        _ => 87, // ERROR_INVALID_PARAMETER
    }
}

// ---- windows of other processes (issue 1463)
//
// HWNDs are system-wide on Windows: a child posts to its parent's window by the number it was
// given. Here each process numbers its windows from a floor of its own (by process id), so a
// number names its process; a message to another process's window goes over the links, and
// the process that owns the number (and has that window: user32 tells window_created and
// window_destroyed) queues it for its message loop. PostMessage, SendMessage and
// SendNotifyMessage reach them; a SendMessage waiting for another process runs the messages
// sent to this one meanwhile, as Windows' does.
//
// NOT handled (each a faked! line where met): pointers in lParam aren't marshalled (the
// receiver reads its own memory); other window functions (IsWindow, GetWindowThreadProcessId)
// see only this process's windows. Not logged: ids of a child's children can repeat its
// siblings' (child.rs init_ids), and a child's 16 Ki-th window leaves its range.

/// The first window number of process `pid` (user32 hands out numbers above it): the first
/// process's is 0x10010 (the desktop's, user32 DESKTOP_HWND) as before; a child's 64 Ki
/// numbers per 8 ids above, from 0x410010 (its children's ids start at 0x200).
pub(crate) fn hwnd_floor_of(pid: u32) -> u32 {
    if pid <= 0x100 {
        0x1_0010
    } else {
        0x1_0010u32.wrapping_add((pid >> 3).wrapping_mul(0x1_0000))
    }
}

/// The first window number of this process.
pub(crate) fn hwnd_floor() -> u32 {
    hwnd_floor_of(super::extra::current_process_id())
}

/// Whether window number `hwnd` is in this process's range.
pub(crate) fn owns(hwnd: u32) -> bool {
    let pid = super::extra::current_process_id();
    let span: u32 = if pid <= 0x100 { 0x1f_0000 } else { 0x1_0000 };
    hwnd.wrapping_sub(hwnd_floor_of(pid)).wrapping_sub(1) < span.wrapping_sub(1)
}

/// This process's windows, for the link threads (user32's state is its message loop's).
static WINDOWS: std::sync::Mutex<std::collections::BTreeSet<u32>> =
    std::sync::Mutex::new(std::collections::BTreeSet::new());

/// user32 made window `hwnd`: messages from other processes may reach it.
pub(crate) fn window_created(hwnd: u32) {
    WINDOWS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(hwnd);
}

/// user32 destroyed window `hwnd`: messages from other processes are refused.
pub(crate) fn window_destroyed(hwnd: u32) {
    WINDOWS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&hwnd);
}

/// A request's window (its first word) is one of this process's.
// Wine: dlls/win32u/window.c get_window_thread: a window that doesn't exist is 0 with
// ERROR_INVALID_WINDOW_HANDLE, and the post or send fails
fn accepts(words: &[u32]) -> bool {
    let hwnd = words.first().copied().unwrap_or(0);
    owns(hwnd)
        && WINDOWS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(&hwnd)
}

fn message(words: &[u32]) -> [u32; 4] {
    let w = |i: usize| words.get(i).copied().unwrap_or(0);
    [w(0), w(1), w(2), w(3)]
}

/// Posts from other processes to this one's windows, until user32's message loop takes them.
static POSTS: std::sync::Mutex<Vec<[u32; 4]>> = std::sync::Mutex::new(Vec::new());

/// A message was sent to this process since the last sent_arrived (QS_SENDMESSAGE's changed bit).
static SENT_ARRIVED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// A POST request: queued if the window is one of this process's; [1] or [0].
fn receive_post(words: &[u32]) -> Vec<u32> {
    if !accepts(words) {
        return vec![0];
    }
    POSTS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push(message(words));
    vec![1]
}

/// The posts other processes made to this one's windows since the last call (user32 queues
/// them on its turn: its state isn't the reader thread's to touch).
pub(crate) fn take_posts() -> Vec<[u32; 4]> {
    std::mem::take(&mut *POSTS.lock().unwrap_or_else(|e| e.into_inner()))
}

#[cfg(unix)]
fn queue_send(link: std::sync::Arc<link::Link>, id: u32, words: &[u32]) {
    link::SENDS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push((message(words), Some((link, id))));
    SENT_ARRIVED.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// A NOTIFY request: queued for the message loop as a sent message whose result nobody waits
/// for, if the window is one of this process's; [1] or [0] at once.
fn receive_notify(words: &[u32]) -> Vec<u32> {
    #[cfg(unix)]
    if accepts(words) {
        link::SENDS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push((message(words), None));
        SENT_ARRIVED.store(true, std::sync::atomic::Ordering::Relaxed);
        return vec![1];
    }
    vec![0]
}

/// Messages other processes sent to this one's windows are waiting (for run_sends).
pub(crate) fn sends_waiting() -> bool {
    #[cfg(unix)]
    {
        !link::SENDS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_empty()
    }
    #[cfg(not(unix))]
    false
}

/// Whether a message was sent to this process since the last call.
pub(crate) fn sent_arrived() -> bool {
    SENT_ARRIVED.swap(false, std::sync::atomic::Ordering::Relaxed)
}

/// Run the messages other processes sent to this one's windows through `call` (the window
/// procedure: user32's send_message), answering each sender with its result.
pub(crate) fn run_sends(call: &mut dyn FnMut([u32; 4]) -> u32) {
    // (Arrivals from now on are looked at again: QS_SENDMESSAGE's changed bit.)
    SENT_ARRIVED.store(false, std::sync::atomic::Ordering::Relaxed);
    #[cfg(unix)]
    loop {
        let next = {
            let mut q = link::SENDS.lock().unwrap_or_else(|e| e.into_inner());
            (!q.is_empty()).then(|| q.remove(0))
        };
        let Some((m, reply)) = next else {
            break;
        };
        let result = call(m);
        if let Some((link, id)) = reply {
            link.reply(SEND, id, &[1, result]);
        }
    }
    #[cfg(not(unix))]
    let _ = call;
}

/// This process has a parent or children to exchange messages with (a message loop then looks
/// for their messages instead of blocking in the host's event wait).
pub(crate) fn linked() -> bool {
    #[cfg(unix)]
    {
        link::has_links() && !link::all_links().is_empty()
    }
    #[cfg(not(unix))]
    false
}

/// Window `hwnd` isn't this process's but another linked process's may be: functions other
/// than the messages' see only this process's windows (see above).
pub(crate) fn maybe_foreign(hwnd: u32) -> bool {
    hwnd != 0 && !owns(hwnd) && linked()
}

/// Ask each linked process to take message `kind` for window `hwnd`: the owner's reply, or None
/// if no linked process has that window. A SEND's wait runs `run` (the messages sent to this
/// process meanwhile) every few milliseconds.
fn to_owner(kind: u32, [hwnd, msg, w, l]: [u32; 4], run: &mut dyn FnMut()) -> Option<Vec<u32>> {
    #[cfg(unix)]
    {
        if owns(hwnd) {
            return None;
        }
        let links = link::all_links();
        if links.is_empty() {
            return None;
        }
        if msg < 0x400 && l != 0 {
            crate::faked::faked!(
                kind: "differs",
                "user32",
                "a message to another process's window: its lParam isn't marshalled (a pointer reads the receiver's memory)"
            );
        }
        for link in &links {
            let Some(id) = link.request(kind, &[hwnd, msg, w, l]) else {
                continue;
            };
            let slice = (kind == SEND).then(|| std::time::Duration::from_millis(5));
            let reply = loop {
                match crate::gil::blocking(|| link.wait_reply(id, slice)) {
                    link::Reply::Got(v) => break Some(v),
                    link::Reply::Closed => break None,
                    link::Reply::Pending => run(),
                }
            };
            if let Some(v) = reply.filter(|r| r.first() == Some(&1)) {
                return Some(v);
            }
        }
        None
    }
    #[cfg(not(unix))]
    {
        let _ = (kind, hwnd, msg, w, l, run);
        None
    }
}

/// PostMessage to window `hwnd` of another process: true once the process that has that
/// window has queued it; false if no linked process has it (an invalid window).
// Wine: dlls/win32u/message.c post_window_message -> server/queue.c send_message (a window of
// another process: its thread's queue, wherever it is)
pub(crate) fn post_foreign(hwnd: u32, msg: u32, w: u32, l: u32) -> bool {
    to_owner(POST, [hwnd, msg, w, l], &mut || {}).is_some()
}

/// SendNotifyMessage to window `hwnd` of another process: true once that process has queued
/// it (its message loop runs it; nothing waits for the result); false if no linked process
/// has that window.
// Wine: dlls/win32u/message.c send_notify_message (another thread's window:
// send_inter_thread_message with MSG_NOTIFY, no reply wait)
pub(crate) fn notify_foreign(hwnd: u32, msg: u32, w: u32, l: u32) -> bool {
    to_owner(NOTIFY, [hwnd, msg, w, l], &mut || {}).is_some()
}

/// SendMessage to window `hwnd` of another process: its window procedure's result, once that
/// process's message loop has run it; None if no linked process has that window. While it
/// waits, `run` runs the messages other processes sent to this one (user32: on its message
/// loop's thread), so two processes sending to each other don't wait on each other for good.
// Wine: dlls/win32u/message.c send_inter_thread_message -> wait_message_reply (the sender's
// own sent messages are processed while it waits for the reply: process_sent_messages)
pub(crate) fn send_foreign(
    hwnd: u32,
    msg: u32,
    w: u32,
    l: u32,
    run: &mut dyn FnMut(),
) -> Option<u32> {
    let r = to_owner(SEND, [hwnd, msg, w, l], run)?;
    Some(r.get(1).copied().unwrap_or(0))
}

// ---- cross-process named events

#[cfg(unix)]
fn encode_event_name(prefix: &[u32], name: &str) -> Vec<u32> {
    let bytes = name.as_bytes();
    let cap = prefix
        .len()
        .saturating_add(1)
        .saturating_add(bytes.len().div_ceil(4));
    let mut out = Vec::with_capacity(cap);
    out.extend_from_slice(prefix);
    out.push(bytes.len() as u32);
    for chunk in bytes.chunks(4) {
        let mut b = [0u8; 4];
        for (dst, &src) in b.iter_mut().zip(chunk) {
            *dst = src;
        }
        out.push(u32::from_le_bytes(b));
    }
    out
}

fn decode_event_name(words: &[u32], offset: usize) -> Option<String> {
    let len = *words.get(offset)? as usize;
    if len > 4096 {
        return None;
    }
    let rest = words.get(offset.checked_add(1)?..)?;
    let mut bytes = Vec::with_capacity(len);
    for &w in rest {
        bytes.extend_from_slice(&w.to_le_bytes());
    }
    bytes.truncate(len);
    String::from_utf8(bytes).ok()
}

#[cfg(unix)]
fn receive_event_query(peer: &std::sync::Arc<Link>, words: &[u32]) -> Vec<u32> {
    let Some(name) = decode_event_name(words, 0) else {
        return vec![0];
    };
    match super::event::query_named_event(&name) {
        Some((manual_reset, signaled)) => {
            link::add_event_subscriber(&name, peer);
            vec![1, u32::from(manual_reset), u32::from(signaled)]
        }
        None => vec![0],
    }
}

#[cfg(unix)]
fn receive_event_op(words: &[u32]) -> Vec<u32> {
    let Some(&op) = words.first() else {
        return vec![0];
    };
    let Some(name) = decode_event_name(words, 1) else {
        return vec![0];
    };
    super::event::apply_owner_event_op(&name, op);
    vec![1]
}

#[cfg(unix)]
fn receive_event_notify(words: &[u32]) -> Vec<u32> {
    let Some(&op) = words.first() else {
        return vec![0];
    };
    let Some(name) = decode_event_name(words, 1) else {
        return vec![0];
    };
    super::event::apply_client_event_notify(&name, op);
    vec![1]
}

#[cfg(unix)]
fn receive_event_consume(words: &[u32]) -> Vec<u32> {
    let Some(name) = decode_event_name(words, 0) else {
        return vec![0];
    };
    vec![u32::from(super::event::consume_owner_event(&name))]
}

/// Ask linked processes whether any owns a named event `name`: `(manual_reset, signaled)`.
/// Records the owning link so later ops and auto-reset consumes talk only to the owner.
pub(crate) fn query_event(name: &str) -> Option<(bool, bool)> {
    #[cfg(unix)]
    {
        if !link::has_links() {
            return None;
        }
        let links = link::all_links();
        if links.is_empty() {
            return None;
        }
        let words = encode_event_name(&[], name);
        let limit = Some(std::time::Duration::from_millis(500));
        for l in &links {
            let Some(id) = l.request(EVENT_QUERY, &words) else {
                continue;
            };
            if let link::Reply::Got(v) = crate::gil::blocking(|| l.wait_reply(id, limit))
                && v.first() == Some(&1)
            {
                let manual = v.get(1).copied().unwrap_or(0) != 0;
                let signaled = v.get(2).copied().unwrap_or(0) != 0;
                link::set_event_owner(name, l.clone());
                return Some((manual, signaled));
            }
        }
        None
    }
    #[cfg(not(unix))]
    {
        let _ = name;
        None
    }
}

/// One-way Owner -> Subscribers notification for a shared named event (never waits for a reply).
pub(crate) fn notify_event_subscribers(name: &str, op: u32) {
    #[cfg(unix)]
    {
        let subs = link::event_subscribers(name);
        if subs.is_empty() {
            return;
        }
        let words = encode_event_name(&[op], name);
        for l in &subs {
            l.send_oneway(EVENT_NOTIFY, &words);
        }
    }
    #[cfg(not(unix))]
    {
        let _ = (name, op);
    }
}

/// One-way Client -> Owner forwarding of SetEvent (1), ResetEvent (2), or PulseEvent (3)
/// (never waits for a reply; FIFO socket ordering serializes it before any following consume).
pub(crate) fn send_event_op_to_owner(name: &str, op: u32) {
    #[cfg(unix)]
    {
        if let Some(owner) = link::get_event_owner(name) {
            let words = encode_event_name(&[op], name);
            owner.send_oneway(EVENT_OP, &words);
        }
    }
    #[cfg(not(unix))]
    {
        let _ = (name, op);
    }
}

/// Client -> Owner atomic consumption of a shared auto-reset event signal (C2): returns true iff
/// this caller won the signal on the authoritative owner.
pub(crate) fn consume_event_from_owner(name: &str) -> bool {
    #[cfg(unix)]
    {
        let Some(owner) = link::get_event_owner(name) else {
            return false;
        };
        let words = encode_event_name(&[], name);
        let Some(id) = owner.request(EVENT_CONSUME, &words) else {
            return false;
        };
        let limit = Some(std::time::Duration::from_millis(500));
        matches!(
            crate::gil::blocking(|| owner.wait_reply(id, limit)),
            link::Reply::Got(v) if v.first() == Some(&1)
        )
    }
    #[cfg(not(unix))]
    {
        let _ = name;
        false
    }
}

pub(crate) fn forget_owner_event(name: &str) {
    #[cfg(unix)]
    link::remove_event_subscribers(name);
    #[cfg(not(unix))]
    let _ = name;
}

pub(crate) fn forget_client_event(name: &str) {
    #[cfg(unix)]
    link::remove_event_owner(name);
    #[cfg(not(unix))]
    let _ = name;
}
