//! Call profile (tc TC_CALL_PROFILE=1): translated code reports every call it makes, so a
//! training run can say which call sites are hot and which targets each indirect site reaches.
//! Native only; `THESEUS_CALL_PROFILE=<file>,<start s>,<secs>` writes the counts taken in that
//! window of wall time (from the first call) to <file> as `kind site target count` lines.

/// How a call site reached its target.
#[repr(u8)]
#[derive(Clone, Copy)]
pub enum CallKind {
    /// `call reg/mem`, through `Context::dispatch`.
    Indirect = 0,
    /// `jmp reg/mem` that left the function (tail calls, import thunks).
    IndirectJump = 1,
    /// `call rel32` to a translated function.
    Direct = 2,
}

#[cfg(not(target_family = "wasm"))]
mod imp {
    use super::CallKind;
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::time::Instant;

    struct Prof {
        out: Option<(String, f64, f64)>,
        t0: Instant,
        n: u64,
        state: u8, // 0 before the window, 1 in it, 2 written
        counts: HashMap<(u8, u32, u32), u64>,
    }

    thread_local! {
        static PROF: RefCell<Prof> = RefCell::new(Prof {
            out: std::env::var("THESEUS_CALL_PROFILE").ok().and_then(|v| {
                let mut p = v.split(',');
                let file = p.next()?.to_string();
                Some((file, p.next()?.parse().ok()?, p.next()?.parse().ok()?))
            }),
            t0: Instant::now(),
            n: 0,
            state: 0,
            counts: HashMap::new(),
        });
    }

    pub fn record(kind: CallKind, site: u32, target: u32) {
        PROF.with(|p| {
            let mut p = p.borrow_mut();
            let Some((file, start, secs)) = p.out.clone() else {
                return;
            };
            p.n += 1;
            if p.n % 4096 == 0 {
                let t = p.t0.elapsed().as_secs_f64();
                if p.state == 0 && t >= start {
                    p.state = 1;
                    eprintln!("call profile: window starts at {t:.1} s");
                } else if p.state == 1 && t >= start + secs {
                    p.state = 2;
                    let mut lines: Vec<_> = p.counts.iter().collect();
                    lines.sort_by(|a, b| b.1.cmp(a.1));
                    let text: String = lines
                        .iter()
                        .map(|((k, s, t), n)| format!("{k} {s:x} {t:x} {n}\n"))
                        .collect();
                    let _ = std::fs::write(&file, text);
                    eprintln!(
                        "call profile: {} pairs written to {file} at {t:.1} s",
                        lines.len()
                    );
                }
            }
            if p.state == 1 {
                *p.counts.entry((kind as u8, site, target)).or_default() += 1;
            }
        })
    }
}

#[cfg(target_family = "wasm")]
mod imp {
    pub fn record(_: super::CallKind, _: u32, _: u32) {}
}

/// Count one call (see the module comment). Out of line: profiled builds aren't timed.
#[inline(never)]
pub fn call_profile(kind: CallKind, site: u32, target: u32) {
    imp::record(kind, site, target)
}
