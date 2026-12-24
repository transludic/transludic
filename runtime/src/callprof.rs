//! Call profile (tc TC_CALL_PROFILE=1): translated code reports every call it makes, so a
//! training run can say which call sites are hot and which targets each indirect site reaches.
//! Native only; `THESEUS_CALL_PROFILE=<file>,<start s>,<secs>` writes the counts taken in that
//! window of wall time (from the first call) to <file> as `kind site target count` lines; a thread
//! that ends inside the window writes what it counted so far.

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
        /// The file, and the window: its start and length in seconds.
        out: Option<(String, f64, f64)>,
        t0: Instant,
        n: u64,
        state: u8, // 0 before the window, 1 in it, 2 written
        counts: HashMap<(u8, u32, u32), u64>,
    }

    impl Prof {
        fn new(out: Option<(String, f64, f64)>) -> Prof {
            Prof {
                out,
                t0: Instant::now(),
                n: 0,
                state: 0,
                counts: HashMap::new(),
            }
        }

        fn record(&mut self, kind: CallKind, site: u32, target: u32) {
            let Some((_, start, secs)) = self.out else {
                return;
            };
            self.n += 1;
            // The first call too, so a window from 0 s counts a short run whole.
            if self.n % 4096 == 0 || self.n == 1 {
                let t = self.t0.elapsed().as_secs_f64();
                if self.state == 0 && t >= start {
                    self.state = 1;
                    eprintln!("call profile: window starts at {t:.1} s");
                } else if self.state == 1 && t >= start + secs {
                    self.write(t);
                }
            }
            if self.state == 1 {
                *self.counts.entry((kind as u8, site, target)).or_default() += 1;
            }
        }

        /// The counts, most frequent first, to the file: once.
        fn write(&mut self, t: f64) {
            let Some((file, ..)) = &self.out else { return };
            self.state = 2;
            let mut lines: Vec<_> = self.counts.iter().collect();
            lines.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
            let text: String = lines
                .iter()
                .map(|((k, s, t), n)| format!("{k} {s:x} {t:x} {n}\n"))
                .collect();
            let _ = std::fs::write(file, text);
            eprintln!(
                "call profile: {} pairs written to {file} at {t:.1} s",
                lines.len()
            );
        }
    }

    /// A thread that ends inside the window (a program shorter than it) still writes its counts.
    impl Drop for Prof {
        fn drop(&mut self) {
            if self.state == 1 {
                self.write(self.t0.elapsed().as_secs_f64());
            }
        }
    }

    thread_local! {
        static PROF: RefCell<Prof> = RefCell::new(Prof::new(
            envvar::var("THESEUS_CALL_PROFILE").ok().and_then(|v| {
                let mut p = v.split(',');
                let file = p.next()?.to_string();
                Some((file, p.next()?.parse().ok()?, p.next()?.parse().ok()?))
            }),
        ));
    }

    pub fn record(kind: CallKind, site: u32, target: u32) {
        PROF.with(|p| p.borrow_mut().record(kind, site, target))
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// A run that ends long before the window does writes what it counted.
        #[test]
        fn short_run_writes_its_file() {
            let file = std::env::temp_dir().join(format!("callprof-{}.txt", std::process::id()));
            let _ = std::fs::remove_file(&file);
            let mut p = Prof::new(Some((file.to_str().unwrap().to_string(), 0.0, 1e9)));
            p.record(CallKind::Direct, 0x40_1000, 0x40_2000);
            p.record(CallKind::Indirect, 0x40_1010, 0x40_3000);
            p.record(CallKind::Direct, 0x40_1000, 0x40_2000);
            assert!(!file.exists());
            drop(p);
            let text = std::fs::read_to_string(&file).unwrap();
            let _ = std::fs::remove_file(&file);
            assert_eq!(text, "2 401000 402000 2\n0 401010 403000 1\n");
        }

        /// Before the window starts nothing is counted, and nothing is written.
        #[test]
        fn nothing_before_the_window() {
            let file =
                std::env::temp_dir().join(format!("callprof-early-{}.txt", std::process::id()));
            let _ = std::fs::remove_file(&file);
            let mut p = Prof::new(Some((file.to_str().unwrap().to_string(), 1e9, 1.0)));
            p.record(CallKind::Direct, 0x40_1000, 0x40_2000);
            drop(p);
            assert!(!file.exists());
        }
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
