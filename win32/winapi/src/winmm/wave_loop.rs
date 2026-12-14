//! waveOut loops (issue 1784): the blocks from a WHDR_BEGINLOOP header through a WHDR_ENDLOOP
//! one play dwLoops times (the BEGINLOOP header's), and are done (WHDR_DONE, WOM_DONE) only after
//! the last time.
//!
//! Microsoft's WAVEHDR documentation: dwLoops is "Number of times to play the loop", the
//! loop running from the WHDR_BEGINLOOP block through the WHDR_ENDLOOP one. Wine's
//! WOD_PushData takes loop_counter = dwLoops at the BEGINLOOP header's end and one off at the
//! ENDLOOP header's, going back to loop_start while any are left; but going back replays the
//! BEGINLOOP header, whose end sets loop_counter = dwLoops again, so a Wine loop of dwLoops >= 2
//! never ends. We follow Microsoft's count (divergence noted here; Wine is the one doing more).
//! dwLoops 0 (Wine's DWORD wraps) loops on until waveOutReset. WOD_MarkDoneHeaders marks a
//! looped header done only once its loop is through. Here the mixer thread hands a block to the
//! stream as it is written: a loop body's first pass plays as it comes, its samples kept, and
//! each later pass is handed over whole (one per refill); a pass that isn't the last carries no
//! header, so no WOM_DONE comes early, and the last pass carries the headers. A BEGINLOOP whose
//! ENDLOOP never comes isn't emulated (faked! once per loop, when it starts): until the ENDLOOP
//! is written, each first-pass header is done as its block plays, as with no loop handling
//! (`played`); one so reported isn't reported again. waveOutBreakLoop is a no-op (faked!,
//! wave.rs).
// Wine: dlls/winmm/waveform.c WOD_PushData, WOD_MarkDoneHeaders, WINMM_BeginPlaying
// provenance: wine-informed dlls/winmm/waveform.c WOD_PushData, WOD_MarkDoneHeaders

/// WAVEHDR dwFlags bits.
pub(super) const WHDR_BEGINLOOP: u32 = 0x4;
pub(super) const WHDR_ENDLOOP: u32 = 0x8;

/// The most stream bytes a loop body is kept for before its ENDLOOP comes; past it the loop is
/// dropped and plays through as with no loop handling (faked!). (With no loop handling nothing
/// is kept.)
pub(super) const BODY_CAP: usize = 4 << 20;

/// One block to hand to the stream: its header (0: a pass that isn't the last, nothing to
/// report), program bytes, and stream samples.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Out {
    pub addr: u32,
    pub len: u32,
    pub samples: Vec<u8>,
}

struct Body {
    addr: u32,
    /// Done as its first pass played, the ENDLOOP not yet written (`played`).
    reported: bool,
    len: u32,
    samples: Vec<u8>,
}

struct Loop {
    body: Vec<Body>,
    /// The ENDLOOP header came.
    ended: bool,
    /// Passes still to play after the one being written.
    left: u32,
    /// The stream bytes of `body`.
    bytes: usize,
}

#[derive(Default)]
pub(super) struct Looper {
    active: Option<Loop>,
    /// First-pass headers still playing when their ENDLOOP was written: held for the last
    /// pass, not done as the first plays (even once the last pass was handed over).
    held: Vec<u32>,
}

impl Looper {
    /// A block written: what to hand to the stream now.
    pub(super) fn written(
        &mut self,
        addr: u32,
        flags: u32,
        loops: u32,
        len: u32,
        samples: Vec<u8>,
    ) -> Out {
        if self.active.is_none() && flags & WHDR_BEGINLOOP != 0 {
            if loops != 1 {
                crate::faked::faked!(
                    "winmm",
                    "waveOutWrite: a WHDR_BEGINLOOP loop with no WHDR_ENDLOOP isn't emulated; \
                     until its ENDLOOP is written each header is done as its block plays"
                );
            }
            // Wine: loop_counter = dwLoops, one taken off per pass (0 wraps: on until reset).
            self.active = Some(Loop {
                body: Vec::new(),
                ended: false,
                left: loops.wrapping_sub(1),
                bytes: 0,
            });
        }
        let Some(lp) = self.active.as_mut() else {
            // Outside a loop (an ENDLOOP without a BEGINLOOP too): played once.
            return Out { addr, len, samples };
        };
        let out = if lp.left == 0 {
            // The only pass: the headers go with it.
            Out { addr, len, samples }
        } else {
            lp.bytes = lp.bytes.saturating_add(samples.len());
            if !lp.ended && flags & WHDR_ENDLOOP == 0 && lp.bytes > BODY_CAP {
                crate::faked::faked!(
                    "winmm",
                    "waveOutWrite: a WHDR_BEGINLOOP loop body over 4 MB with no WHDR_ENDLOOP yet \
                     isn't kept; the loop is dropped and plays through once"
                );
                // Its headers are queued with their blocks, done as they play (`played`).
                self.active = None;
                return Out { addr, len, samples };
            }
            lp.body.push(Body {
                addr,
                reported: false,
                len,
                samples: samples.clone(),
            });
            // Its header goes with it; `played` says whether it is done then or held.
            Out { addr, len, samples }
        };
        if flags & WHDR_ENDLOOP != 0 {
            lp.ended = true;
            self.held
                .extend(lp.body.iter().filter(|b| !b.reported).map(|b| b.addr));
            if lp.left == 0 {
                self.active = None;
            }
        }
        out
    }

    /// The next pass of a loop whose ENDLOOP came, if any is left: its blocks for the stream.
    pub(super) fn replay(&mut self) -> Option<Vec<Out>> {
        let lp = self.active.as_mut().filter(|lp| lp.ended && lp.left != 0)?;
        lp.left = lp.left.saturating_sub(1);
        // A body with no samples ends at once: replaying it would never fill the stream.
        if lp.body.iter().all(|b| b.samples.is_empty()) {
            lp.left = 0;
        }
        let last = lp.left == 0;
        let out = lp
            .body
            .iter()
            .map(|b| Out {
                addr: if last && !b.reported { b.addr } else { 0 },
                len: b.len,
                samples: b.samples.clone(),
            })
            .collect();
        if last {
            self.active = None;
        }
        Some(out)
    }

    /// A block's first pass played: whether its header is done now. A loop body's is held
    /// for the last pass once the ENDLOOP was written; before that it is done as it plays (an
    /// ENDLOOP may never come, faked! in `written`), and not again.
    pub(super) fn played(&mut self, addr: u32) -> bool {
        if let Some(i) = self.held.iter().position(|&a| a == addr) {
            self.held.remove(i);
            return false;
        }
        if let Some(b) = self
            .active
            .as_mut()
            .filter(|lp| !lp.ended)
            .and_then(|lp| lp.body.iter_mut().find(|b| b.addr == addr && !b.reported))
        {
            b.reported = true;
        }
        true
    }

    /// waveOutReset: the loop is dropped; the headers it holds that no pass has reported yet,
    /// in order (Wine: WINMM_Reset marks every queued header done, loop_counter = 0).
    pub(super) fn reset(&mut self) -> Vec<u32> {
        self.held.clear();
        self.active
            .take()
            .map(|lp| {
                lp.body
                    .into_iter()
                    .filter(|b| !b.reported)
                    .map(|b| b.addr)
                    .collect()
            })
            .unwrap_or_default()
    }
}
