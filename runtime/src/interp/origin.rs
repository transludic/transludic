//! Where code the translation doesn't have comes from (deusex-web issue 2852): a flat DOS
//! program may write or load code while it runs, which tc can't have translated and the
//! interpreter has to run. Its own code, unchanged since it was loaded, tc should have found:
//! that is reported as a tc gap, an error, so it gets fixed instead of being interpreted
//! unnoticed.
//!
//! The DOS layer hands over the image as loaded (`keep_image`). Without it (Windows programs)
//! `of` knows nothing and reports are as they were.

use std::sync::Mutex;

use iced_x86::FlowControl;

use crate::{Context, Mappings, Memory};

/// One of the program's objects as loaded: `size` bytes at `addr`, those past `bytes` zero.
struct Object {
    addr: u32,
    size: u32,
    bytes: Box<[u8]>,
}

static IMAGE: Mutex<Vec<Object>> = Mutex::new(Vec::new());

/// Keeps the program's image (`mappings`' sections) as `memory` holds it now: call it once the
/// image is in place, before any of its code runs. It replaces an image kept before.
pub fn keep_image(memory: &Memory, mappings: &Mappings) {
    let object = |m: &crate::Mapping| {
        let at = crate::fold(m.addr) as usize;
        let bytes = memory
            .bytes
            .get(at..at.saturating_add(m.size as usize))
            .unwrap_or_default();
        let used = bytes.iter().rposition(|&b| b != 0).map_or(0, |i| i + 1);
        Object {
            addr: m.addr,
            size: m.size,
            bytes: bytes.get(..used).unwrap_or_default().into(),
        }
    };
    let sections = mappings.vec().iter().filter(|m| m.section);
    *IMAGE.lock().unwrap() = sections.map(object).collect();
}

/// Where the code at an address comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Origin {
    /// The program's image: the instruction there is the one loaded. `changed`: the first byte
    /// written since, in the straight-line code from there.
    Image { changed: Option<u32> },
    /// Written over the image, or into its zero-filled data.
    Written,
    /// Outside the image: code the program made or loaded.
    Outside,
}

/// Where the code at `pc` comes from; None if no image was kept.
pub(super) fn of(ctx: &Context, pc: u32) -> Option<Origin> {
    let image = IMAGE.lock().unwrap();
    if image.is_empty() {
        return None;
    }
    let loaded = |addr: u32| {
        image.iter().find_map(|o| {
            let off = addr.checked_sub(o.addr).filter(|&off| off < o.size)?;
            Some(o.bytes.get(off as usize).copied().unwrap_or(0))
        })
    };
    if loaded(pc).is_none() {
        return Some(Origin::Outside);
    }
    let mut at = pc;
    for _ in 0..super::MAX_BLOCK {
        let (instr, bytes) = super::decode_at(ctx, at);
        // An invalid instruction may have no length: its first byte decides.
        let len = instr.len().max(1);
        let changed = (at..=u32::MAX)
            .zip(bytes.iter().take(len))
            .find(|&(a, b)| loaded(a) != Some(*b))
            .map(|(a, _)| a);
        if changed.is_some() {
            return Some(if at == pc {
                Origin::Written
            } else {
                Origin::Image { changed }
            });
        }
        if instr.is_invalid() || instr.flow_control() != FlowControl::Next {
            break;
        }
        at = instr.next_ip32();
    }
    Some(Origin::Image { changed: None })
}

impl Origin {
    /// The report of the first entry at `pc`, whose code is `bytes`.
    pub(super) fn log(self, pc: u32, bytes: &str) {
        match self {
            Origin::Image { changed } => {
                let changed = changed.map_or(String::new(), |a| {
                    format!(" (the program changed it from {a:#x} on)")
                });
                log::error!(
                    "tc gap at {pc:#x}: the program's own code as loaded{changed}, not \
                     translated; bytes {bytes}: interpreting"
                );
            }
            Origin::Written => log::warn!(
                "interp: code the program wrote at {pc:#x} (bytes {bytes}): interpreting"
            ),
            Origin::Outside => log::warn!(
                "interp: code outside the program's image at {pc:#x}, made or loaded at run \
                 time (bytes {bytes}): interpreting"
            ),
        }
    }
}
