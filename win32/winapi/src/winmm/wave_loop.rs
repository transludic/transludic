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
//! dwLoops 0 (Wine's DWORD wraps) loops on until waveOutReset or waveOutBreakLoop. A
//! BEGINLOOP whose ENDLOOP doesn't come before the program stops writing and the stream runs
//! dry (Microsoft's docs don't say what happens) plays through, its held headers done and the
//! loop cleared (reset), faked!. WOD_MarkDoneHeaders marks a
//! looped header done only once its loop is through. Here the mixer thread hands a block to the
//! stream as it is written: a loop body's first pass plays as it comes, its samples kept, and
//! each later pass is handed over whole (one per refill). A pass that isn't the last goes to the
//! stream as a block with no header, so no WOM_DONE comes early; the last pass carries the
//! headers.
// Wine: dlls/winmm/waveform.c WOD_PushData, WOD_MarkDoneHeaders, WINMM_BeginPlaying
// provenance: wine-informed dlls/winmm/waveform.c WOD_PushData, WOD_MarkDoneHeaders

/// WAVEHDR dwFlags bits.
pub(super) const WHDR_BEGINLOOP: u32 = 0x4;
pub(super) const WHDR_ENDLOOP: u32 = 0x8;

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
    len: u32,
    samples: Vec<u8>,
}

struct Loop {
    body: Vec<Body>,
    /// The ENDLOOP header came.
    ended: bool,
    /// Passes still to play after the one being written.
    left: u32,
}

#[derive(Default)]
pub(super) struct Looper {
    active: Option<Loop>,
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
            // Wine: loop_counter = dwLoops, one taken off per pass (0 wraps: on until reset).
            self.active = Some(Loop {
                body: Vec::new(),
                ended: false,
                left: loops.wrapping_sub(1),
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
            lp.body.push(Body {
                addr,
                len,
                samples: samples.clone(),
            });
            Out {
                addr: 0,
                len,
                samples,
            }
        };
        if flags & WHDR_ENDLOOP != 0 {
            lp.ended = true;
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
                addr: if last { b.addr } else { 0 },
                len: b.len,
                samples: b.samples.clone(),
            })
            .collect();
        if last {
            self.active = None;
        }
        Some(out)
    }

    /// No pass after those already handed to the stream: waveOutBreakLoop ("the blocks making
    /// up the loop are played to the end before the loop is terminated", Microsoft's
    /// waveOutBreakLoop doc; Wine's waveOutBreakLoop sets loop_counter = 0). The headers held back by passes already handed over,
    /// in order, to report once those play; blocks written after it up to an ENDLOOP play once,
    /// with their headers.
    pub(super) fn finish(&mut self) -> Vec<u32> {
        let Some(lp) = self.active.as_mut() else {
            return Vec::new();
        };
        lp.left = 0;
        let held = std::mem::take(&mut lp.body)
            .into_iter()
            .map(|b| b.addr)
            .collect();
        if lp.ended {
            self.active = None;
        }
        held
    }

    /// A loop begun whose ENDLOOP hasn't come, holding headers back.
    pub(super) fn open_without_end(&self) -> bool {
        self.active
            .as_ref()
            .is_some_and(|lp| !lp.ended && !lp.body.is_empty())
    }

    /// waveOutReset: the loop is dropped; the headers it holds that no pass has reported yet,
    /// in order (Wine: WINMM_Reset marks every queued header done, loop_counter = 0).
    pub(super) fn reset(&mut self) -> Vec<u32> {
        self.active
            .take()
            .map(|lp| lp.body.into_iter().map(|b| b.addr).collect())
            .unwrap_or_default()
    }
}
