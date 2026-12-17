//! THESEUS_DOS_STATS=1: once a second, what the program asked of the emulated hardware and how
//! the host spent the time (port polls, BIOS calls, frames drawn and presented, idle waits), to
//! see where a program spins and what waiting saves.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

#[derive(Clone, Copy)]
#[repr(usize)]
pub enum Stat {
    /// Port 3DAh (input status: retrace) reads.
    Retrace,
    /// PIT counter reads (port 40h).
    Pit,
    /// Keyboard controller reads (60h, 64h).
    Kbd,
    /// Port 61h reads (the refresh toggle some programs time by).
    Port61,
    /// int 1Ah (BIOS clock), int 16h (keyboard), int 33h (mouse), int 10h (video).
    Int1a,
    Int16,
    Int33,
    Int10,
    /// Hardware interrupts delivered: the timer, the keyboard, the Sound Blaster.
    Irq0,
    Irq1,
    IrqSb,
    /// Frames the program finished (vga.rs frame_done) and frames presented to the host.
    Drawn,
    Presented,
    /// Presents skipped because the page showed nothing new since the last.
    Unchanged,
    /// Frames the host didn't take (the web page busy: Surface::post_indexed, issue 1916), each
    /// owed to the next periodic present.
    Refused,
    /// Idle waits (idle.rs) and their total time in microseconds.
    Waits,
    WaitUs,
    /// Runs of the program's real-mode code: DPMI 0300h-0302h, reflected IRQs.
    RmCall,
    RmIrq,
    /// Writes to the Sound Blaster's DSP (2x Ch) and to the OPL (388h-38Bh, 2x0h-2x3h, 2x8h-2x9h).
    Dsp,
    Opl,
    /// Poll idle waits (idle.rs) and their total time in microseconds.
    IdleWaits,
    IdleUs,
    /// Memory spins found (idle.rs memory_spin), each followed by a wait for an interrupt.
    Spins,
    Count,
}

const NAMES: [&str; Stat::Count as usize] = [
    "3da",
    "pit",
    "kbd",
    "61h",
    "int1a",
    "int16",
    "int33",
    "int10",
    "irq0",
    "irq1",
    "irqsb",
    "drawn",
    "presented",
    "unchanged",
    "refused",
    "waits",
    "wait_us",
    "rmcall",
    "rmirq",
    "dsp",
    "opl",
    "iwaits",
    "iwait_us",
    "spins",
];

static COUNTS: [AtomicU32; Stat::Count as usize] =
    [const { AtomicU32::new(0) }; Stat::Count as usize];

pub fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| host::env_var("THESEUS_DOS_STATS").is_some_and(|v| v != "0"))
}

#[inline]
pub fn count(s: Stat) {
    add(s, 1);
}

#[inline]
pub fn add(s: Stat, n: u32) {
    COUNTS[s as usize].fetch_add(n, Ordering::Relaxed);
}

/// Log the counts and reset them, at most once a second (host ms `now`).
pub fn log(now_ms: u32) {
    static LAST: AtomicU64 = AtomicU64::new(0);
    if !on() {
        return;
    }
    let now = now_ms as u64;
    let last = LAST.load(Ordering::Relaxed);
    if last == 0 {
        LAST.store(now.max(1), Ordering::Relaxed);
        return;
    }
    if now.wrapping_sub(last) < 1000 {
        return;
    }
    LAST.store(now, Ordering::Relaxed);
    let mut line = format!("dos stats ({} ms):", now - last);
    for (c, name) in COUNTS.iter().zip(NAMES) {
        let v = c.swap(0, Ordering::Relaxed);
        line.push_str(&format!(" {name}={v}"));
    }
    // Guest byte accesses the VGA planes took (mode X; runtime vga_planar), with the feature.
    if runtime::vga_planar::HOOKED {
        let (r, w) = runtime::vga_planar::take_counts();
        line.push_str(&format!(" planar_rd={r} planar_wr={w}"));
    }
    log::info!("{line}");
}
