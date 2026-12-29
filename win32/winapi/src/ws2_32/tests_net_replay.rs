//! What the replay tests of the socket recordings share (kernel32/testdata/sock_*.wine.txt): the
//! rows of the probes' common.h, printed from our calls, and the comparison. A recorded row that
//! isn't replayed, or where ours deliberately differs, is named in the test with the reason.

use super::tests_net_util::*;
use crate::ws2_32;
use runtime::Context;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

/// How long to wait for something that is expected to happen: only a guard against a hang.
pub const GUARD: i32 = 60_000;
pub const FIONBIO: i32 = 0x8004_667eu32 as i32;
pub const FIONREAD: i32 = 0x4004_667fu32 as i32;
pub const SOL_SOCKET: i32 = 0xffff;
pub const SO_LINGER: i32 = 0x80;
pub const SO_RCVTIMEO: i32 = 0x1006;
pub const SO_ERROR: i32 = 0x1007;

/// Guest memory of the calls' arguments (beside tests_net_util's ADDR, LEN and BUF).
const SA: u32 = 0xc000;
pub const RAW: u32 = 0xc200;
pub const OUT: u32 = 0xc300;
pub const OPT: u32 = 0xc400;
pub const OPT_LEN: u32 = 0xc410;
const NAME: u32 = 0xc480;
const NAME_LEN: u32 = 0xc4a0;
pub const DATA: u32 = 0xc500;
pub const READ_SET: u32 = 0x10000;
pub const WRITE_SET: u32 = 0x11000;
pub const EXCEPT_SET: u32 = 0x12000;
pub const TIMEVAL: u32 = 0x13000;
/// The vectored calls' WSABUF array, buffers, count and flags, and the text they send.
pub const VEC: u32 = 0x20000;
pub const B1: u32 = 0x20100;
pub const B2: u32 = 0x20200;
pub const COUNT: u32 = 0x20300;
pub const FLAGS: u32 = 0x20304;
pub const SRC: u32 = 0x20400;
/// 8 MB, all zero.
pub const HUGE: u32 = 0x10_0000;
pub const HUGE_LEN: usize = 8 << 20;
pub const MAIN_SIZE: usize = HUGE as usize + HUGE_LEN + 0x1000;
pub const JOB_SIZE: usize = 0x20000;

pub fn wr(ctx: &mut Context, at: u32, bytes: &[u8]) {
    assert!(crate::guest::write_user(&mut ctx.memory, at, bytes));
}

pub fn rd(ctx: &Context, at: u32, n: usize) -> Vec<u8> {
    crate::guest::user_bytes(&ctx.memory, at, n)
        .unwrap()
        .to_vec()
}

pub fn fill(ctx: &mut Context, at: u32, n: usize, byte: u8) {
    wr(ctx, at, &vec![byte; n]);
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn sockaddr(family: u16, ip: u32, port: [u8; 2]) -> [u8; 16] {
    let mut a = [0u8; 16];
    [a[0], a[1]] = family.to_le_bytes();
    [a[2], a[3]] = port;
    [a[4], a[5], a[6], a[7]] = ip.to_be_bytes();
    a
}

pub const LOCALHOST: u32 = 0x7f00_0001;

/// The fields of the address at `at`, the port as a relation to `same` (common.h put_addr).
pub fn addr_text(ctx: &Context, at: u32, same: [u8; 2]) -> String {
    let b = rd(ctx, at, 16);
    // sin_family is a short to the probe.
    let family = i16::from_le_bytes([b[0], b[1]]) as i32 as u32;
    let port = [b[2], b[3]];
    let port = if same != [0, 0] && port == same {
        "same"
    } else if port == [0, 0] {
        "0"
    } else {
        "other"
    };
    let ip = u32::from_be_bytes([b[4], b[5], b[6], b[7]]);
    let zero = if b[8..].iter().all(|&b| b == 0) {
        "0"
    } else if b[8..].iter().all(|&b| b == 0xcc) {
        "cc"
    } else {
        "mixed"
    };
    format!(" family {family:04x} port {port} addr {ip:08x} zero {zero}")
}

pub fn kind(socket: i32) -> &'static str {
    if socket == -1 { "invalid" } else { "socket" }
}

/// What a call on another thread came to.
pub struct Done {
    pub ret: i32,
    pub err: u32,
    pub data: Vec<u8>,
}

pub type Job = std::thread::JoinHandle<Option<Done>>;

/// Run `f` on a guest thread of its own, the last error preset.
pub fn job(
    size: usize,
    long: bool,
    f: impl FnOnce(&mut Context) -> (i32, Vec<u8>) + Send + 'static,
) -> Job {
    static TID: AtomicU32 = AtomicU32::new(20);
    let tid = TID.fetch_add(1, Ordering::Relaxed);
    guest_thread(tid, size, move |ctx| {
        #[cfg(feature = "x64")]
        {
            ctx.cpu.long_mode = long;
        }
        #[cfg(not(feature = "x64"))]
        assert!(!long, "a 64-bit recording needs the x64 build");
        ws2_32::WSASetLastError(ctx, 0x1234);
        let (ret, data) = f(ctx);
        Done {
            ret,
            err: error(ctx),
            data,
        }
    })
}

/// Whether the call has returned within `ms`.
pub fn returned(j: &Job, ms: i32) -> bool {
    let start = Instant::now();
    while !j.is_finished() {
        if start.elapsed() >= Duration::from_millis(ms as u64) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    true
}

pub fn finish(j: Job) -> Done {
    assert!(returned(&j, GUARD), "a call that should return is stuck");
    j.join().unwrap().expect("the thread ran to its end")
}

pub fn sleep(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
}

pub struct Probe {
    pub ctx: Context,
    pub rows: Vec<String>,
    next_addr: u32,
}

impl Probe {
    /// As the probes' start_probe: a started process.
    pub fn new() -> Probe {
        Probe {
            ctx: setup(MAIN_SIZE),
            rows: Vec::new(),
            next_addr: 0,
        }
    }

    /// As new, the calls made by a 64-bit caller (`long`) or a 32-bit one from here on.
    pub fn caller(long: bool) -> Probe {
        let mut p = Probe::new();
        #[cfg(feature = "x64")]
        {
            p.ctx.cpu.long_mode = long;
        }
        assert_eq!(p.long(), long, "a 64-bit recording needs the x64 build");
        p
    }

    /// The WSABUF array at VEC: {len, buf}, the pointer aligned to its width.
    pub fn wsabufs(&mut self, bufs: &[(u32, u32)]) -> u32 {
        let stride: u32 = if self.long() { 16 } else { 8 };
        for (i, &(buf, len)) in bufs.iter().enumerate() {
            let at = VEC + i as u32 * stride;
            fill(&mut self.ctx, at, stride as usize, 0);
            wr(&mut self.ctx, at, &len.to_le_bytes());
            wr(&mut self.ctx, at + stride / 2, &buf.to_le_bytes());
        }
        VEC
    }

    pub fn word(&self, at: u32) -> u32 {
        u32::from_le_bytes(rd(&self.ctx, at, 4).try_into().unwrap())
    }

    pub fn long(&self) -> bool {
        self.ctx.cpu.long_mode()
    }

    pub fn push(&mut self, row: impl Into<String>) {
        self.rows.push(row.into());
    }

    /// A call with its last error, preset to 0x1234.
    pub fn call(&mut self, f: impl FnOnce(&mut Context) -> i32) -> (i32, u32) {
        ws2_32::WSASetLastError(&mut self.ctx, 0x1234);
        let r = f(&mut self.ctx);
        (r, error(&mut self.ctx))
    }

    pub fn row(&mut self, name: &str, f: impl FnOnce(&mut Context) -> i32) -> i32 {
        let (r, e) = self.call(f);
        self.push(format!("{name}: ret {r} err {e}"));
        r
    }

    /// A call that returns a socket.
    pub fn socket_row(&mut self, name: &str, f: impl FnOnce(&mut Context) -> i32) -> u32 {
        let (r, e) = self.call(f);
        self.push(format!("{name}: {} err {e}", kind(r)));
        r as u32
    }

    /// A sockaddr_in (eight can be live at once).
    pub fn at(&mut self, ip: u32, port: [u8; 2]) -> u32 {
        let at = SA + self.next_addr % 8 * 16;
        self.next_addr += 1;
        wr(&mut self.ctx, at, &sockaddr(2, ip, port));
        at
    }

    pub fn lo(&mut self, port: [u8; 2]) -> u32 {
        self.at(LOCALHOST, port)
    }

    pub fn data(&mut self, bytes: &[u8]) -> u32 {
        wr(&mut self.ctx, DATA, bytes);
        DATA
    }

    pub fn tcp(&mut self) -> u32 {
        tcp(&mut self.ctx)
    }

    pub fn udp(&mut self) -> u32 {
        let s = ws2_32::socket(&mut self.ctx, 2, 2, 17);
        assert_ne!(s, -1);
        s as u32
    }

    pub fn close(&mut self, s: u32) {
        ws2_32::closesocket(&mut self.ctx, s);
    }

    pub fn send(&mut self, s: u32, bytes: &[u8], flags: i32) -> i32 {
        let at = self.data(bytes);
        ws2_32::send(&mut self.ctx, s, at, bytes.len() as i32, flags)
    }

    pub fn sendto(&mut self, s: u32, bytes: &[u8], port: [u8; 2]) -> i32 {
        let to = self.lo(port);
        let at = self.data(bytes);
        ws2_32::sendto(&mut self.ctx, s, at, bytes.len() as i32, 0, to, 16)
    }

    pub fn nonblock(&mut self, s: u32, on: u32) {
        wr(&mut self.ctx, OPT, &on.to_le_bytes());
        ws2_32::ioctlsocket(&mut self.ctx, s, FIONBIO, OPT);
    }

    /// Set a 4-byte option.
    pub fn set(&mut self, s: u32, level: i32, name: i32, value: u32) -> i32 {
        wr(&mut self.ctx, OPT, &value.to_le_bytes());
        ws2_32::setsockopt(&mut self.ctx, s, level, name, OPT, 4)
    }

    /// SO_LINGER {on, seconds}.
    pub fn linger(&mut self, s: u32, on: u16, secs: u16) {
        let v = u32::from(on) | u32::from(secs) << 16;
        assert_eq!(self.set(s, SOL_SOCKET, SO_LINGER, v), 0);
    }

    /// getsockopt into a 0xcc int: the result and the value and length after.
    pub fn get(&mut self, s: u32, level: i32, name: i32) -> (i32, u32, i32, u32) {
        fill(&mut self.ctx, OPT, 4, 0xcc);
        wr(&mut self.ctx, OPT_LEN, &4u32.to_le_bytes());
        let (r, e) = self.call(|c| ws2_32::getsockopt(c, s, level, name, OPT, OPT_LEN));
        let v = i32::from_le_bytes(rd(&self.ctx, OPT, 4).try_into().unwrap());
        let len = u32::from_le_bytes(rd(&self.ctx, OPT_LEN, 4).try_into().unwrap());
        (r, e, v, len)
    }

    /// getsockname's port, 0 if it fails.
    pub fn port_of(&mut self, s: u32) -> [u8; 2] {
        fill(&mut self.ctx, NAME, 16, 0);
        wr(&mut self.ctx, NAME_LEN, &16u32.to_le_bytes());
        ws2_32::getsockname(&mut self.ctx, s, NAME, NAME_LEN);
        rd(&self.ctx, NAME + 2, 2).try_into().unwrap()
    }

    /// A socket bound to 127.0.0.1 (`stream`: TCP) and its port.
    pub fn bound(&mut self, stream: bool) -> (u32, [u8; 2]) {
        let s = if stream { self.tcp() } else { self.udp() };
        let at = self.lo([0, 0]);
        assert_eq!(ws2_32::bind(&mut self.ctx, s, at, 16), 0);
        let port = self.port_of(s);
        (s, port)
    }

    pub fn listener(&mut self) -> (u32, [u8; 2]) {
        let (s, port) = self.bound(true);
        assert_eq!(ws2_32::listen(&mut self.ctx, s, 0x7fff_ffff), 0);
        (s, port)
    }

    /// A connected pair: (the connecting end, the accepted one).
    pub fn pair(&mut self) -> (u32, u32) {
        let (l, port) = self.listener();
        let c = self.tcp();
        let at = self.lo(port);
        assert_eq!(ws2_32::connect(&mut self.ctx, c, at, 16), 0);
        assert_eq!(self.wait_read(l, GUARD), 1);
        let a = ws2_32::accept(&mut self.ctx, l, 0, 0);
        assert_ne!(a, -1);
        self.close(l);
        (c, a as u32)
    }

    fn set_entry_layout(&self) -> (u32, u32) {
        if self.ctx.cpu.long_mode() {
            (8, 8)
        } else {
            (4, 4)
        }
    }

    /// An fd_set at `at` holding `socks`.
    pub fn fd_set(&mut self, at: u32, socks: &[u32]) {
        let (start, size) = self.set_entry_layout();
        wr(&mut self.ctx, at, &(socks.len() as u32).to_le_bytes());
        for (i, &s) in socks.iter().enumerate() {
            let b = u64::from(s).to_le_bytes();
            wr(
                &mut self.ctx,
                at + start + i as u32 * size,
                &b[..size as usize],
            );
        }
    }

    pub fn entry(&self, at: u32, i: u32) -> u32 {
        let (start, size) = self.set_entry_layout();
        u32::from_le_bytes(rd(&self.ctx, at + start + i * size, 4).try_into().unwrap())
    }

    pub fn count(&self, at: u32) -> u32 {
        u32::from_le_bytes(rd(&self.ctx, at, 4).try_into().unwrap())
    }

    pub fn in_set(&self, at: u32, s: u32) -> bool {
        (0..self.count(at).min(64)).any(|i| self.entry(at, i) == s)
    }

    pub fn timeval(&mut self, sec: i32, usec: i32) {
        wr(&mut self.ctx, TIMEVAL, &sec.to_le_bytes());
        wr(&mut self.ctx, TIMEVAL + 4, &usec.to_le_bytes());
    }

    /// select on one socket in one set (0 read, 1 write, 2 except).
    pub fn wait_for(&mut self, s: u32, which: usize, ms: i32) -> i32 {
        let at = [READ_SET, WRITE_SET, EXCEPT_SET][which];
        self.fd_set(at, &[s]);
        self.timeval(ms / 1000, ms % 1000 * 1000);
        let mut sets = [0; 3];
        sets[which] = at;
        ws2_32::select(&mut self.ctx, 0, sets[0], sets[1], sets[2], TIMEVAL)
    }

    pub fn wait_read(&mut self, s: u32, ms: i32) -> i32 {
        self.wait_for(s, 0, ms)
    }

    /// select with the socket in all three sets.
    pub fn sel3(&mut self, name: &str, s: u32, ms: i32) {
        for at in [READ_SET, WRITE_SET, EXCEPT_SET] {
            self.fd_set(at, &[s]);
        }
        self.timeval(ms / 1000, ms % 1000 * 1000);
        let (r, e) = self.call(|c| ws2_32::select(c, 0, READ_SET, WRITE_SET, EXCEPT_SET, TIMEVAL));
        let mut row = format!("{name}: ret {r} err {e}");
        if r >= 0 {
            row += &format!(
                " read {} write {} except {}",
                i32::from(self.in_set(READ_SET, s)),
                i32::from(self.in_set(WRITE_SET, s)),
                i32::from(self.in_set(EXCEPT_SET, s))
            );
        }
        self.push(row);
    }

    /// recv into a 0xcc buffer: the result and the first `show` bytes.
    pub fn recv_row(&mut self, name: &str, s: u32, len: i32, flags: i32, show: usize) {
        fill(&mut self.ctx, BUF, 256, 0xcc);
        let (r, e) = self.call(|c| ws2_32::recv(c, s, BUF, len, flags));
        let buf = hex(&rd(&self.ctx, BUF, show));
        self.push(format!("{name}: ret {r} err {e} buf {buf}"));
    }

    /// getsockname or getpeername with a full buffer.
    pub fn name_row(&mut self, name: &str, s: u32, peer: bool, same: [u8; 2]) {
        fill(&mut self.ctx, OUT, 16, 0xcc);
        wr(&mut self.ctx, LEN, &16u32.to_le_bytes());
        let (r, e) = self.call(|c| {
            if peer {
                ws2_32::getpeername(c, s, OUT, LEN)
            } else {
                ws2_32::getsockname(c, s, OUT, LEN)
            }
        });
        let len = i32::from_le_bytes(rd(&self.ctx, LEN, 4).try_into().unwrap());
        let addr = addr_text(&self.ctx, OUT, same);
        self.push(format!("{name}: ret {r} err {e} len {len}{addr}"));
    }

    /// Compare the rows with a recording's. `skip`: recorded rows, by the start of their line,
    /// that aren't replayed. `differs`: rows where ours is deliberately another line.
    pub fn compare(&self, recording: &str, skip: &[&str], differs: &[(&str, &str)]) {
        let recorded: Vec<&str> = recording
            .lines()
            .filter(|l| !l.starts_with('#') && *l != "end")
            .collect();
        for name in skip.iter().chain(differs.iter().map(|d| &d.0)) {
            assert!(
                recorded.iter().any(|l| l.starts_with(name)),
                "no recorded row starts with {name:?}"
            );
        }
        let expected: Vec<&str> = recorded
            .into_iter()
            .filter(|l| !skip.iter().any(|s| l.starts_with(s)))
            .map(|l| {
                differs
                    .iter()
                    .find(|d| l.starts_with(d.0))
                    .map_or(l, |d| d.1)
            })
            .collect();
        let mut wrong = String::new();
        let mut count = 0;
        for i in 0..expected.len().max(self.rows.len()) {
            let want = expected.get(i).copied().unwrap_or("(no row)");
            let got = self.rows.get(i).map_or("(no row)", String::as_str);
            if want != got {
                count += 1;
                if count <= 40 {
                    wrong += &format!("row {i}\n  want {want}\n  got  {got}\n");
                }
            }
        }
        assert!(count == 0, "{count} rows differ:\n{wrong}");
    }
}
