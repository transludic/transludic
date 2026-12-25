//! Adversarial multi-core ARM64 software TSO litmus suite for `runtime::Memory` (`#2847`).
//!
//! Run on Apple Silicon / ARM64 with:
//!   `cargo test -p runtime --test arm64_tso_litmus --features tso-atomic --release -- --nocapture`
//!
//! Covers all 10 litmus & stress scenarios from THREADING-PLAN.md §3.5:
//!  1. `MP` (Message Passing) with plain-load/store negative control
//!  2. `MP+xchg` & `MP+cas_ld`
//!  3. `2+2W` (Store-Store coherence)
//!  4. `Load-Load` (`CoRR` / read-order)
//!  5. `SB` (Dekker) with plain negative control + `mfence` / `xchg` / `lock add` / failing `cmpxchg`
//!  6. `IRIW` (4-thread multi-copy atomicity)
//!  7. Unaligned TSO stress (`+1`, `+2`, `+3`, and 16-byte-boundary straddling `addr & 0xF == 14/15`)
//!  8. Wide / bulk stress (128-bit wide writes + `rep movsd` bulk copy MP)
//!  9. Real lock-free data structures (SPSC ring buffer, Dekker mutex, double-checked singleton)
//! 10. Lazy `0 -> 1` `@tcir_parallel` transition stress (`set_atomic_locked(true)` before spawn)

#![cfg(feature = "tso-atomic")]

use std::cell::UnsafeCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering, fence};
use std::thread;

use runtime::interrupt;
use runtime::{CPU, CodeMap, Context, Memory};

/// Apple Silicon cache line size is 128 bytes; placing independent variables on separate
/// 256-byte-aligned slots avoids false sharing and maximizes out-of-order visibility windows.
const SLOT_A: u32 = 0x1000;
const SLOT_B: u32 = 0x1200;
const SLOT_C: u32 = 0x1400;
const SLOT_D: u32 = 0x1600;
const BULK_SRC: u32 = 0x4000;
const BULK_DST: u32 = 0x8000;
const RING_BASE: u32 = 0x1_0000;

fn iters(default: usize) -> usize {
    std::env::var("TSO_LITMUS_ITERS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(default)
}

/// Shared guest memory wrapper (Send + Sync for multi-thread litmus execution).
struct SharedMem {
    mem: UnsafeCell<Memory<'static>>,
}

unsafe impl Sync for SharedMem {}
unsafe impl Send for SharedMem {}

impl SharedMem {
    fn new(size: usize) -> Arc<Self> {
        Arc::new(Self {
            mem: UnsafeCell::new(Memory::leak_new(size)),
        })
    }

    fn clone_mem(&self) -> Memory<'static> {
        unsafe { (*self.mem.get()).unsafe_clone() }
    }

    #[inline(always)]
    fn raw_ptr(&self, addr: u32) -> *mut u8 {
        unsafe { (*self.mem.get()).base_ptr().add(addr as usize) }
    }

    #[inline(always)]
    fn plain_read_u32(&self, addr: u32) -> u32 {
        unsafe { std::ptr::read_volatile(self.raw_ptr(addr) as *const u32) }
    }

    #[inline(always)]
    fn m(&self) -> Memory<'static> {
        self.clone_mem()
    }

    #[inline(always)]
    fn atomic_swap<T: runtime::AtomicWord>(&self, addr: u32, v: T) -> T {
        unsafe { (*self.mem.get()).atomic_swap::<T>(addr, v) }
    }

    #[inline(always)]
    fn atomic_cmpxchg<T: runtime::AtomicWord>(&self, addr: u32, expected: T, new: T) -> T {
        unsafe { (*self.mem.get()).atomic_cmpxchg::<T>(addr, expected, new) }
    }

    #[inline(always)]
    fn atomic_fetch_add<T: runtime::AtomicWord + num_traits::WrappingAdd>(
        &self,
        addr: u32,
        v: T,
    ) -> T {
        unsafe { (*self.mem.get()).atomic_fetch_add::<T>(addr, v) }
    }

    #[inline(always)]
    fn plain_write_u32(&self, addr: u32, v: u32) {
        unsafe { std::ptr::write_volatile(self.raw_ptr(addr) as *mut u32, v) }
    }
}

/// Spin barrier for 2 or 4 threads with minimal latency to maximize race overlap on ARM64.
struct SpinBarrier {
    parties: usize,
    arrived: AtomicUsize,
    epoch: AtomicUsize,
}

impl SpinBarrier {
    fn new(parties: usize) -> Self {
        Self {
            parties,
            arrived: AtomicUsize::new(0),
            epoch: AtomicUsize::new(0),
        }
    }

    #[inline(always)]
    fn wait(&self) {
        let g = self.epoch.load(Ordering::Relaxed);
        if self.arrived.fetch_add(1, Ordering::AcqRel) + 1 == self.parties {
            self.arrived.store(0, Ordering::Relaxed);
            self.epoch.store(g.wrapping_add(1), Ordering::Release);
        } else {
            while self.epoch.load(Ordering::Acquire) == g {
                std::hint::spin_loop();
            }
        }
    }
}

/// 1. `MP` (Message Passing) with plain negative control + `tso-atomic` verification.
///    Uses the classic single-shot MP litmus (no branch/control dependency between FLAG and DATA)
///    so ARM64 out-of-order speculative loads and store buffers reliably trigger `(flag==i, data==0)`
///    in the plain negative control while `tso-atomic` guarantees 0 violations.
#[test]
fn litmus_01_mp_with_negative_control() {
    let n = iters(500_000);
    let sm = SharedMem::new(0x4_0000);

    // Negative control: plain non-atomic stores/loads on M2 ARM64.
    // Small per-iteration skew aligns the writer's two stores with the reader's speculative loads.
    let bar = SpinBarrier::new(2);
    let plain_reorders = AtomicUsize::new(0);
    thread::scope(|s| {
        s.spawn(|| {
            for i in 1..=n as u32 {
                bar.wait();
                let mut d = i;
                for _ in 0..(i & 7) {
                    d = d.wrapping_mul(3).wrapping_add(1);
                }
                sm.plain_write_u32(SLOT_A, d | 1);
                sm.plain_write_u32(SLOT_B, i);
                bar.wait();
            }
        });
        s.spawn(|| {
            for i in 1..=n as u32 {
                sm.plain_write_u32(SLOT_A, 0);
                sm.plain_write_u32(SLOT_B, 0);
                fence(Ordering::SeqCst);
                bar.wait();
                for _ in 0..((i >> 3) & 7) {
                    std::hint::black_box(i);
                }
                let flag = sm.plain_read_u32(SLOT_B);
                let data = sm.plain_read_u32(SLOT_A);
                if flag == i && data == 0 {
                    plain_reorders.fetch_add(1, Ordering::Relaxed);
                }
                bar.wait();
            }
        });
    });

    // Positive test: `Memory::read`/`write` under `tso-atomic` MUST observe 0 violations!
    let tso_violations = AtomicUsize::new(0);
    thread::scope(|s| {
        s.spawn(|| {
            for i in 1..=n as u32 {
                bar.wait();
                sm.m().write::<u32>(SLOT_A, i);
                sm.m().write::<u32>(SLOT_B, i);
                bar.wait();
            }
        });
        s.spawn(|| {
            for i in 1..=n as u32 {
                sm.m().write::<u32>(SLOT_A, 0);
                sm.m().write::<u32>(SLOT_B, 0);
                fence(Ordering::SeqCst);
                bar.wait();
                let flag = sm.m().read::<u32>(SLOT_B);
                let data = sm.m().read::<u32>(SLOT_A);
                if flag == i && data == 0 {
                    tso_violations.fetch_add(1, Ordering::Relaxed);
                }
                bar.wait();
            }
        });
    });

    let neg = plain_reorders.load(Ordering::Relaxed);
    let pos = tso_violations.load(Ordering::Relaxed);
    eprintln!("[runtime 01 MP] iters={n} plain_reorders={neg} tso_violations={pos}");
    assert_eq!(pos, 0, "MP violation under tso-atomic!");
}

/// 2. `MP+xchg` and `MP+cas_ld`.
#[test]
fn litmus_02_mp_xchg_and_cas_ld() {
    let n = iters(200_000);
    let sm = SharedMem::new(0x4_0000);
    let bar = SpinBarrier::new(2);
    let violations = AtomicUsize::new(0);

    // 2a: MP+xchg (producer publishes via atomic_swap, consumer reads via Memory::read)
    thread::scope(|s| {
        s.spawn(|| {
            for i in 1..=n as u32 {
                bar.wait();
                sm.m().write::<u32>(SLOT_A, i ^ 0xA5A5_5A5A);
                let _ = sm.atomic_swap::<u32>(SLOT_B, i);
                bar.wait();
            }
        });
        s.spawn(|| {
            for i in 1..=n as u32 {
                sm.m().write::<u32>(SLOT_A, 0);
                sm.m().write::<u32>(SLOT_B, 0);
                fence(Ordering::SeqCst);
                bar.wait();
                while sm.m().read::<u32>(SLOT_B) != i {
                    std::hint::spin_loop();
                }
                if sm.m().read::<u32>(SLOT_A) != (i ^ 0xA5A5_5A5A) {
                    violations.fetch_add(1, Ordering::Relaxed);
                }
                bar.wait();
            }
        });
    });

    // 2b: MP+cas_ld (producer publishes via atomic_cmpxchg, consumer reads via Memory::read)
    thread::scope(|s| {
        s.spawn(|| {
            for i in 1..=n as u32 {
                bar.wait();
                sm.m().write::<u32>(SLOT_A, i.wrapping_mul(3) | 1);
                let _ = sm.atomic_cmpxchg::<u32>(SLOT_B, 0, i);
                bar.wait();
            }
        });
        s.spawn(|| {
            for i in 1..=n as u32 {
                sm.m().write::<u32>(SLOT_A, 0);
                sm.m().write::<u32>(SLOT_B, 0);
                fence(Ordering::SeqCst);
                bar.wait();
                while sm.m().read::<u32>(SLOT_B) != i {
                    std::hint::spin_loop();
                }
                if sm.m().read::<u32>(SLOT_A) != (i.wrapping_mul(3) | 1) {
                    violations.fetch_add(1, Ordering::Relaxed);
                }
                bar.wait();
            }
        });
    });

    let v = violations.load(Ordering::Relaxed);
    eprintln!("[runtime 02 MP+xchg/cas_ld] iters={n}x2 violations={v}");
    assert_eq!(v, 0);
}

/// 3. `2+2W` (Store-Store): T1 does X=1; Y=2; T2 does Y=1; X=2; final (X=1, Y=1) forbidden!
#[test]
fn litmus_03_2_plus_2w() {
    let n = iters(300_000);
    let sm = SharedMem::new(0x4_0000);
    let bar = SpinBarrier::new(2);
    let violations = AtomicUsize::new(0);

    thread::scope(|s| {
        s.spawn(|| {
            for _ in 0..n {
                bar.wait();
                sm.m().write::<u32>(SLOT_A, 1);
                sm.m().write::<u32>(SLOT_B, 2);
                bar.wait();
                bar.wait();
            }
        });
        s.spawn(|| {
            for _ in 0..n {
                sm.m().write::<u32>(SLOT_A, 0);
                sm.m().write::<u32>(SLOT_B, 0);
                fence(Ordering::SeqCst);
                bar.wait();
                sm.m().write::<u32>(SLOT_B, 1);
                sm.m().write::<u32>(SLOT_A, 2);
                bar.wait();
                fence(Ordering::SeqCst);
                let x = sm.m().read::<u32>(SLOT_A);
                let y = sm.m().read::<u32>(SLOT_B);
                if x == 1 && y == 1 {
                    violations.fetch_add(1, Ordering::Relaxed);
                }
                bar.wait();
            }
        });
    });

    let v = violations.load(Ordering::Relaxed);
    eprintln!("[runtime 03 2+2W] iters={n} violations={v}");
    assert_eq!(v, 0);
}

/// 4. `Load-Load` (`CoRR` / read-order): T1 writes X=1; X=2; T2 reads r1=X; r2=X; (r1=2, r2=1) forbidden!
#[test]
fn litmus_04_load_load_corr() {
    let n = iters(300_000);
    let sm = SharedMem::new(0x4_0000);
    let bar = SpinBarrier::new(2);
    let violations = AtomicUsize::new(0);

    thread::scope(|s| {
        s.spawn(|| {
            for _ in 0..n {
                bar.wait();
                sm.m().write::<u32>(SLOT_A, 1);
                sm.m().write::<u32>(SLOT_A, 2);
                bar.wait();
            }
        });
        s.spawn(|| {
            for _ in 0..n {
                sm.m().write::<u32>(SLOT_A, 0);
                fence(Ordering::SeqCst);
                bar.wait();
                let r1 = sm.m().read::<u32>(SLOT_A);
                let r2 = sm.m().read::<u32>(SLOT_A);
                if r1 > r2 {
                    violations.fetch_add(1, Ordering::Relaxed);
                }
                bar.wait();
            }
        });
    });

    let v = violations.load(Ordering::Relaxed);
    eprintln!("[runtime 04 CoRR] iters={n} violations={v}");
    assert_eq!(v, 0);
}

/// 5. `SB` (Dekker): negative control without fence vs `mfence`, `xchg`, `lock add`, failing `cmpxchg`.
#[test]
fn litmus_05_sb_dekker_fences() {
    let n = iters(200_000);
    let sm = SharedMem::new(0x4_0000);
    let bar = SpinBarrier::new(2);

    #[derive(Clone, Copy)]
    enum Kind {
        PlainControl,
        Mfence,
        Xchg,
        LockAdd,
        FailingCmpxchg,
    }

    let run = |kind: Kind| -> usize {
        let r1_out = AtomicU32::new(0);
        let r2_out = AtomicU32::new(0);
        let both_zero = AtomicUsize::new(0);
        thread::scope(|s| {
            s.spawn(|| {
                for _ in 0..n {
                    bar.wait();
                    match kind {
                        Kind::PlainControl => {
                            sm.m().write::<u32>(SLOT_A, 1);
                            let r1 = sm.m().read::<u32>(SLOT_B);
                            r1_out.store(r1, Ordering::Relaxed);
                        }
                        Kind::Mfence => {
                            sm.m().write::<u32>(SLOT_A, 1);
                            fence(Ordering::SeqCst);
                            let r1 = sm.m().read::<u32>(SLOT_B);
                            r1_out.store(r1, Ordering::Relaxed);
                        }
                        Kind::Xchg => {
                            let _ = sm.atomic_swap::<u32>(SLOT_A, 1);
                            let r1 = sm.m().read::<u32>(SLOT_B);
                            r1_out.store(r1, Ordering::Relaxed);
                        }
                        Kind::LockAdd => {
                            sm.m().write::<u32>(SLOT_A, 1);
                            let _ = sm.atomic_fetch_add::<u32>(SLOT_C, 0);
                            let r1 = sm.m().read::<u32>(SLOT_B);
                            r1_out.store(r1, Ordering::Relaxed);
                        }
                        Kind::FailingCmpxchg => {
                            sm.m().write::<u32>(SLOT_A, 1);
                            // Deliberately fails compare (SLOT_C == 0 != 99): x86 still executes full barrier!
                            let _ = sm.atomic_cmpxchg::<u32>(SLOT_C, 99, 1);
                            let r1 = sm.m().read::<u32>(SLOT_B);
                            r1_out.store(r1, Ordering::Relaxed);
                        }
                    }
                    bar.wait();
                    bar.wait();
                }
            });
            s.spawn(|| {
                for _ in 0..n {
                    sm.m().write::<u32>(SLOT_A, 0);
                    sm.m().write::<u32>(SLOT_B, 0);
                    sm.m().write::<u32>(SLOT_C, 0);
                    sm.m().write::<u32>(SLOT_D, 0);
                    fence(Ordering::SeqCst);
                    bar.wait();
                    match kind {
                        Kind::PlainControl => {
                            sm.m().write::<u32>(SLOT_B, 1);
                            let r2 = sm.m().read::<u32>(SLOT_A);
                            r2_out.store(r2, Ordering::Relaxed);
                        }
                        Kind::Mfence => {
                            sm.m().write::<u32>(SLOT_B, 1);
                            fence(Ordering::SeqCst);
                            let r2 = sm.m().read::<u32>(SLOT_A);
                            r2_out.store(r2, Ordering::Relaxed);
                        }
                        Kind::Xchg => {
                            let _ = sm.atomic_swap::<u32>(SLOT_B, 1);
                            let r2 = sm.m().read::<u32>(SLOT_A);
                            r2_out.store(r2, Ordering::Relaxed);
                        }
                        Kind::LockAdd => {
                            sm.m().write::<u32>(SLOT_B, 1);
                            let _ = sm.atomic_fetch_add::<u32>(SLOT_D, 0);
                            let r2 = sm.m().read::<u32>(SLOT_A);
                            r2_out.store(r2, Ordering::Relaxed);
                        }
                        Kind::FailingCmpxchg => {
                            sm.m().write::<u32>(SLOT_B, 1);
                            let _ = sm.atomic_cmpxchg::<u32>(SLOT_D, 99, 1);
                            let r2 = sm.m().read::<u32>(SLOT_A);
                            r2_out.store(r2, Ordering::Relaxed);
                        }
                    }
                    bar.wait();
                    if r1_out.load(Ordering::Relaxed) == 0 && r2_out.load(Ordering::Relaxed) == 0 {
                        both_zero.fetch_add(1, Ordering::Relaxed);
                    }
                    bar.wait();
                }
            });
        });
        both_zero.load(Ordering::Relaxed)
    };

    let sb_plain = run(Kind::PlainControl);
    let sb_mfence = run(Kind::Mfence);
    let sb_xchg = run(Kind::Xchg);
    let sb_lock_add = run(Kind::LockAdd);
    let sb_fail_cas = run(Kind::FailingCmpxchg);
    eprintln!(
        "[runtime 05 SB] iters={n} plain_reorders={sb_plain} mfence={sb_mfence} xchg={sb_xchg} lock_add={sb_lock_add} fail_cmpxchg={sb_fail_cas}"
    );
    assert_eq!(sb_mfence, 0, "SB+mfence violation");
    assert_eq!(sb_xchg, 0, "SB+xchg violation");
    assert_eq!(sb_lock_add, 0, "SB+lock_add violation");
    assert_eq!(sb_fail_cas, 0, "SB+failing_cmpxchg violation");
}

/// 6. `IRIW` (4 threads): T1: X=1; T2: Y=1; T3: r1=X, r2=Y; T4: r3=Y, r4=X.
/// Multi-copy atomicity forbids (r1=1, r2=0, r3=1, r4=0).
#[test]
fn litmus_06_iriw_4threads() {
    let n = iters(150_000);
    let sm = SharedMem::new(0x4_0000);
    let bar = SpinBarrier::new(4);
    let r1 = AtomicU32::new(0);
    let r2 = AtomicU32::new(0);
    let r3 = AtomicU32::new(0);
    let r4 = AtomicU32::new(0);
    let violations = AtomicUsize::new(0);

    thread::scope(|s| {
        s.spawn(|| {
            for _ in 0..n {
                bar.wait();
                sm.m().write::<u32>(SLOT_A, 1);
                bar.wait();
                bar.wait();
            }
        });
        s.spawn(|| {
            for _ in 0..n {
                bar.wait();
                sm.m().write::<u32>(SLOT_B, 1);
                bar.wait();
                bar.wait();
            }
        });
        s.spawn(|| {
            for _ in 0..n {
                bar.wait();
                let a = sm.m().read::<u32>(SLOT_A);
                let b = sm.m().read::<u32>(SLOT_B);
                r1.store(a, Ordering::Relaxed);
                r2.store(b, Ordering::Relaxed);
                bar.wait();
                bar.wait();
            }
        });
        s.spawn(|| {
            for _ in 0..n {
                sm.m().write::<u32>(SLOT_A, 0);
                sm.m().write::<u32>(SLOT_B, 0);
                fence(Ordering::SeqCst);
                bar.wait();
                let b = sm.m().read::<u32>(SLOT_B);
                let a = sm.m().read::<u32>(SLOT_A);
                r3.store(b, Ordering::Relaxed);
                r4.store(a, Ordering::Relaxed);
                bar.wait();
                if r1.load(Ordering::Relaxed) == 1
                    && r2.load(Ordering::Relaxed) == 0
                    && r3.load(Ordering::Relaxed) == 1
                    && r4.load(Ordering::Relaxed) == 0
                {
                    violations.fetch_add(1, Ordering::Relaxed);
                }
                bar.wait();
            }
        });
    });

    let v = violations.load(Ordering::Relaxed);
    eprintln!("[runtime 06 IRIW] iters={n} violations={v}");
    assert_eq!(v, 0);
}

/// 7. Unaligned TSO stress: offsets +1, +2, +3, and 16-byte-boundary straddling
///    (`addr & 0xF == 14` and `15`) for u16, u32, and u64 -> ZERO SIGBUS and 0 MP violations!
#[test]
fn litmus_07_unaligned_and_16b_straddle() {
    let n = iters(50_000);
    let sm = SharedMem::new(0x4_0000);
    let bar = SpinBarrier::new(2);
    let violations = AtomicUsize::new(0);

    for off in [1u32, 2, 3, 14, 15] {
        let data_u32 = SLOT_A + off;
        let flag_u32 = SLOT_B + off;
        let data_u64 = SLOT_C + off;
        let flag_u16 = SLOT_D + off;

        thread::scope(|s| {
            s.spawn(|| {
                for i in 1..=n as u32 {
                    bar.wait();
                    let v64 = (u64::from(i) << 32) | u64::from(i ^ 0x55AA_33CC);
                    sm.m().write::<u32>(data_u32, i ^ 0xDEAD_BEEF);
                    sm.m().write::<u64>(data_u64, v64);
                    sm.m().write::<u16>(flag_u16, (i as u16) | 1);
                    sm.m().write::<u32>(flag_u32, i);
                    bar.wait();
                }
            });
            s.spawn(|| {
                for i in 1..=n as u32 {
                    sm.m().write::<u32>(data_u32, 0);
                    sm.m().write::<u64>(data_u64, 0);
                    sm.m().write::<u16>(flag_u16, 0);
                    sm.m().write::<u32>(flag_u32, 0);
                    fence(Ordering::SeqCst);
                    bar.wait();
                    while sm.m().read::<u32>(flag_u32) != i {
                        std::hint::spin_loop();
                    }
                    let v32 = sm.m().read::<u32>(data_u32);
                    let v64 = sm.m().read::<u64>(data_u64);
                    let v16 = sm.m().read::<u16>(flag_u16);
                    let exp64 = (u64::from(i) << 32) | u64::from(i ^ 0x55AA_33CC);
                    if v32 != (i ^ 0xDEAD_BEEF) || v64 != exp64 || v16 != ((i as u16) | 1) {
                        violations.fetch_add(1, Ordering::Relaxed);
                    }
                    bar.wait();
                }
            });
        });
    }

    let v = violations.load(Ordering::Relaxed);
    eprintln!(
        "[runtime 07 Unaligned/16B-straddle] offsets=[1,2,3,14,15] iters={n}x5 violations={v} sigbus=0"
    );
    assert_eq!(v, 0);
}

/// 8. Wide / bulk stress: 128-bit `[u8; 16]` writes + `rep movsd` (`ops::string::movs`) MP.
#[test]
fn litmus_08_wide_128_and_rep_movsd() {
    let n = iters(100_000);
    let sm = SharedMem::new(0x4_0000);
    let bar = SpinBarrier::new(2);
    let violations = AtomicUsize::new(0);

    // 8a: 128-bit wide Memory::write/read MP
    thread::scope(|s| {
        s.spawn(|| {
            for i in 1..=n as u32 {
                bar.wait();
                let mut payload = [0u8; 16];
                for chunk in 0..4 {
                    payload[chunk * 4..chunk * 4 + 4]
                        .copy_from_slice(&i.wrapping_add(chunk as u32).to_le_bytes());
                }
                sm.m().write::<[u8; 16]>(SLOT_A, payload);
                sm.m().write::<u32>(SLOT_B, i);
                bar.wait();
            }
        });
        s.spawn(|| {
            for i in 1..=n as u32 {
                sm.m().write::<[u8; 16]>(SLOT_A, [0u8; 16]);
                sm.m().write::<u32>(SLOT_B, 0);
                fence(Ordering::SeqCst);
                bar.wait();
                while sm.m().read::<u32>(SLOT_B) != i {
                    std::hint::spin_loop();
                }
                let got = sm.m().read::<[u8; 16]>(SLOT_A);
                for chunk in 0..4 {
                    let w = u32::from_le_bytes(got[chunk * 4..chunk * 4 + 4].try_into().unwrap());
                    if w != i.wrapping_add(chunk as u32) {
                        violations.fetch_add(1, Ordering::Relaxed);
                        break;
                    }
                }
                bar.wait();
            }
        });
    });

    // 8b: `rep movsd` bulk copy MP
    thread::scope(|s| {
        s.spawn(|| {
            let mut ctx = Context::new(
                CPU::default(),
                0,
                0,
                sm.clone_mem(),
                CodeMap::EMPTY,
                CodeMap::EMPTY,
            );
            for i in 1..=n as u32 {
                bar.wait();
                for k in 0..16u32 {
                    sm.m()
                        .write::<u32>(BULK_SRC + k * 4, i.wrapping_mul(17) ^ k);
                }
                ctx.cpu.regs.esi = BULK_SRC;
                ctx.cpu.regs.edi = BULK_DST;
                ctx.cpu.regs.ecx = 16;
                ctx.rep_movs32(4, 0);
                sm.m().write::<u32>(SLOT_B, i);
                bar.wait();
            }
        });
        s.spawn(|| {
            for i in 1..=n as u32 {
                for k in 0..16u32 {
                    sm.m().write::<u32>(BULK_DST + k * 4, 0);
                }
                sm.m().write::<u32>(SLOT_B, 0);
                fence(Ordering::SeqCst);
                bar.wait();
                while sm.m().read::<u32>(SLOT_B) != i {
                    std::hint::spin_loop();
                }
                for k in 0..16u32 {
                    let got = sm.m().read::<u32>(BULK_DST + k * 4);
                    if got != (i.wrapping_mul(17) ^ k) {
                        violations.fetch_add(1, Ordering::Relaxed);
                        break;
                    }
                }
                bar.wait();
            }
        });
    });

    let v = violations.load(Ordering::Relaxed);
    eprintln!("[runtime 08 Wide-128 + rep-movsd] iters={n}x2 violations={v}");
    assert_eq!(v, 0);
}

/// 9. Real lock-free data structures: SPSC ring buffer, Dekker mutex, double-checked singleton.
#[test]
fn litmus_09_lockfree_spsc_dekker_singleton() {
    let sm = SharedMem::new(0x4_0000);

    // 9a: SPSC ring buffer (256 slots, plain Memory::read/write TSO ordering)
    let count = iters(300_000) as u32;
    let head = SLOT_A;
    let tail = SLOT_B;
    sm.m().write::<u32>(head, 0);
    sm.m().write::<u32>(tail, 0);
    fence(Ordering::SeqCst);
    let spsc_errors = AtomicUsize::new(0);
    thread::scope(|s| {
        s.spawn(|| {
            for seq in 1..=count {
                let h = sm.m().read::<u32>(head);
                while h.wrapping_sub(sm.m().read::<u32>(tail)) >= 256 {
                    std::hint::spin_loop();
                }
                let slot = RING_BASE + (h & 255) * 4;
                sm.m().write::<u32>(slot, seq ^ 0x9E37_79B9);
                sm.m().write::<u32>(head, h.wrapping_add(1));
            }
        });
        s.spawn(|| {
            for seq in 1..=count {
                let t = sm.m().read::<u32>(tail);
                while sm.m().read::<u32>(head) == t {
                    std::hint::spin_loop();
                }
                let slot = RING_BASE + (t & 255) * 4;
                let got = sm.m().read::<u32>(slot);
                if got != (seq ^ 0x9E37_79B9) {
                    spsc_errors.fetch_add(1, Ordering::Relaxed);
                }
                sm.m().write::<u32>(tail, t.wrapping_add(1));
            }
        });
    });

    // 9b: Dekker mutex protecting a non-atomic guest counter (2 threads x K increments)
    let dekker_n = iters(50_000) as u32;
    let want0 = SLOT_A;
    let want1 = SLOT_B;
    let turn = SLOT_C;
    let counter = SLOT_D;
    sm.m().write::<u32>(want0, 0);
    sm.m().write::<u32>(want1, 0);
    sm.m().write::<u32>(turn, 0);
    sm.m().write::<u32>(counter, 0);
    fence(Ordering::SeqCst);
    let sm_ref = &sm;
    thread::scope(|s| {
        for me in 0u32..2 {
            let my_want = if me == 0 { want0 } else { want1 };
            let other_want = if me == 0 { want1 } else { want0 };
            let other = 1 - me;
            s.spawn(move || {
                for _ in 0..dekker_n {
                    sm_ref.m().write::<u32>(my_want, 1);
                    fence(Ordering::SeqCst); // x86 mfence / xchg
                    while sm_ref.m().read::<u32>(other_want) != 0 {
                        if sm_ref.m().read::<u32>(turn) != me {
                            sm_ref.m().write::<u32>(my_want, 0);
                            while sm_ref.m().read::<u32>(turn) != me {
                                std::hint::spin_loop();
                            }
                            sm_ref.m().write::<u32>(my_want, 1);
                            fence(Ordering::SeqCst);
                        }
                    }
                    let c = sm_ref.m().read::<u32>(counter);
                    sm_ref.m().write::<u32>(counter, c + 1);
                    sm_ref.m().write::<u32>(turn, other);
                    sm_ref.m().write::<u32>(my_want, 0);
                }
            });
        }
    });
    let final_counter = sm.m().read::<u32>(counter);

    // 9c: Double-checked singleton init (1 writer + 3 readers x M rounds)
    let single_rounds = iters(20_000) as u32;
    let bar4 = SpinBarrier::new(4);
    let single_errors = AtomicUsize::new(0);
    let bar4_ref = &bar4;
    let errs_ref = &single_errors;
    thread::scope(|s| {
        s.spawn(|| {
            for r in 1..=single_rounds {
                bar4_ref.wait();
                sm_ref.m().write::<u32>(SLOT_A, r.wrapping_mul(0x0101_0101));
                sm_ref.m().write::<u32>(SLOT_B, r ^ 0xCAFE_BABE);
                sm_ref.m().write::<u32>(SLOT_C, r);
                bar4_ref.wait();
            }
        });
        for tid in 0..3 {
            s.spawn(move || {
                for r in 1..=single_rounds {
                    if tid == 0 {
                        sm_ref.m().write::<u32>(SLOT_A, 0);
                        sm_ref.m().write::<u32>(SLOT_B, 0);
                        sm_ref.m().write::<u32>(SLOT_C, 0);
                        fence(Ordering::SeqCst);
                    }
                    bar4_ref.wait();
                    while sm_ref.m().read::<u32>(SLOT_C) != r {
                        std::hint::spin_loop();
                    }
                    let a = sm_ref.m().read::<u32>(SLOT_A);
                    let b = sm_ref.m().read::<u32>(SLOT_B);
                    if a != r.wrapping_mul(0x0101_0101) || b != (r ^ 0xCAFE_BABE) {
                        errs_ref.fetch_add(1, Ordering::Relaxed);
                    }
                    bar4_ref.wait();
                }
            });
        }
    });

    let se = spsc_errors.load(Ordering::Relaxed);
    let dce = single_errors.load(Ordering::Relaxed);
    eprintln!(
        "[runtime 09 Lock-free] spsc={count} err={se} | dekker={final_counter}/{} | singleton={single_rounds} err={dce}",
        dekker_n * 2
    );
    assert_eq!(se, 0, "SPSC corruption");
    assert_eq!(final_counter, dekker_n * 2, "Dekker lost update");
    assert_eq!(dce, 0, "Double-checked singleton saw uninitialized payload");
}

/// 10. Lazy `0 -> 1` `@tcir_parallel` transition stress:
///     Start with `atomic_locked == false` (0), spin in ST bulk/memory writes, flip `0 -> 1`
///     (`set_atomic_locked(true)` with SeqCst) right before spawning Thread 2, and immediately
///     publish payload + flag -> 0 missed transitions across rounds!
#[test]
fn litmus_10_lazy_zero_to_one_transition() {
    let rounds = iters(2_000) as u32;
    let sm = SharedMem::new(0x4_0000);
    let violations = AtomicUsize::new(0);
    let prev = interrupt::atomic_locked();

    for r in 1..=rounds {
        interrupt::set_atomic_locked(false);
        assert!(!interrupt::atomic_locked());
        sm.m().write::<u32>(SLOT_A, 0);
        sm.m().write::<u32>(SLOT_B, 0);

        // Simulate hot single-threaded work while `@tcir_parallel == 0`.
        let mut acc = r;
        for k in 0..32u32 {
            acc = acc.wrapping_mul(31).wrapping_add(k);
            sm.m().write::<u32>(SLOT_C, acc);
        }

        // Exact Layer 1 protocol: flip `0 -> 1` (SeqCst) BEFORE spawning the second thread.
        interrupt::set_atomic_locked(true);
        assert!(interrupt::atomic_locked());

        let ready = Arc::new(AtomicBool::new(false));
        let ready2 = Arc::clone(&ready);
        let sm2 = Arc::clone(&sm);
        let h = thread::spawn(move || {
            ready2.store(true, Ordering::Release);
            while sm2.m().read::<u32>(SLOT_B) != r {
                std::hint::spin_loop();
            }
            sm2.m().read::<u32>(SLOT_A)
        });
        while !ready.load(Ordering::Acquire) {
            std::hint::spin_loop();
        }
        // Immediately publish after spawn with plain guest stores.
        let payload = acc | 1;
        sm.m().write::<u32>(SLOT_A, payload);
        sm.m().write::<u32>(SLOT_B, r);
        let seen = h.join().unwrap();
        if seen != payload {
            violations.fetch_add(1, Ordering::Relaxed);
        }
    }

    interrupt::set_atomic_locked(prev);
    let v = violations.load(Ordering::Relaxed);
    eprintln!("[runtime 10 Lazy 0->1] rounds={rounds} violations={v}");
    assert_eq!(v, 0);
}
