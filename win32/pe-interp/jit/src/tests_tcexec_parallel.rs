//! Guest threads that run in parallel (`@tcir_parallel` not 0) take the copy of an optimised
//! loop that keeps every guest access. A single thread gets the same result from either copy, so
//! no run can tell a swapped test: these read the module's text. check_target runs `sites` over
//! every module an execution test compiles.

/// One test of the scheduler's mode.
pub(crate) struct Site<'a> {
    pub kind: &'static str,
    /// The labels the test branches to; empty for "words", which selects a count of 0 instead.
    serial: String,
    parallel: String,
    /// The LLVM function it is in.
    func: &'a str,
}

impl Site<'_> {
    /// The function's text from label `from` to label `to`.
    fn between(&self, from: &str, to: &str) -> &str {
        let (_, rest) = (self.func.split_once(&format!("\n{from}:\n")))
            .unwrap_or_else(|| panic!("no label {from}\n{}", self.func));
        let (text, _) = (rest.split_once(&format!("\n{to}:\n")))
            .unwrap_or_else(|| panic!("no label {to} after {from}\n{}", self.func));
        text
    }

    /// The loop block that label `at` enters, up to the next one.
    fn block(&self, at: &str) -> &str {
        let (_, rest) = self.func.split_once(&format!("\n{at}:\n")).unwrap();
        let to = rest
            .lines()
            .filter_map(|l| l.trim().strip_prefix("br label %b"))
            .filter_map(|l| l.split(',').next())
            .find(|n| n.bytes().all(|c| c.is_ascii_digit()))
            .unwrap_or_else(|| panic!("{at} enters no block\n{}", self.func));
        let (_, rest) = self.func.split_once(&format!("\nb{to}:\n")).unwrap();
        let next = |l: &str| {
            l.strip_prefix('b')
                .and_then(|l| l.strip_suffix(':'))
                .is_some_and(|n| n.bytes().all(|c| c.is_ascii_digit()))
        };
        let end: usize = (rest.split_inclusive('\n'))
            .take_while(|l| !next(l.trim_end()))
            .map(str::len)
            .sum();
        &rest[..end]
    }
}

fn uses<'a>(func: &'a str, v: &str) -> Vec<&'a str> {
    let name = |c: char| c.is_ascii_alphanumeric() || matches!(c, '%' | '_' | '.');
    func.lines()
        .map(str::trim)
        .filter(|l| !l.starts_with(&format!("{v} = ")))
        .filter(|l| l.split(|c| !name(c)).any(|t| t == v))
        .collect()
}

/// The mode tests of module `ll`. Each compares the mode with 0, may `and` that with other
/// conditions, and then branches: true (guests take turns) to the cached copy, false to the one
/// with every access. Panics on a test of any other shape.
pub(crate) fn sites(ll: &str) -> Vec<Site<'_>> {
    let mut found = Vec::new();
    for func in ll.split("\ndefine ") {
        for l in func.lines().map(str::trim) {
            let Some((mode, "load atomic i8, ptr @tcir_parallel monotonic, align 1")) =
                l.split_once(" = ")
            else {
                continue;
            };
            let one = |v: &str| {
                let u = uses(func, v);
                assert_eq!(u.len(), 1, "{v} is used {} times: {u:?}", u.len());
                u[0]
            };
            let test = one(mode);
            let (mut v, rhs) = test.split_once(" = ").unwrap_or((test, ""));
            assert_eq!(rhs, format!("icmp eq i8 {mode}, 0"), "the mode test");
            let (kind, serial, parallel) = loop {
                let l = one(v);
                if let Some(rest) = l.strip_prefix(&format!("br i1 {v}, label %")) {
                    let mut to = rest.split(", ");
                    let serial = to.next().unwrap();
                    let parallel = to.next().unwrap().strip_prefix("label %").unwrap();
                    if mode == "%fraction_parallel" {
                        assert_eq!((serial, parallel), ("fraction", "windows"));
                        break ("fraction", serial.to_string(), parallel.to_string());
                    }
                    if matches!(
                        mode,
                        "%ext_parallel" | "%dot_parallel" | "%aligned_parallel"
                    ) {
                        assert!(
                            serial
                                .strip_prefix('b')
                                .is_some_and(|s| s.parse::<usize>().is_ok())
                        );
                        assert_eq!(parallel, "other");
                        let kind = if mode == "%aligned_parallel" {
                            "aligned"
                        } else if mode == "%ext_parallel" {
                            "extrema"
                        } else {
                            "dot"
                        };
                        break (kind, serial.to_string(), parallel.to_string());
                    }
                    if let Some(id) = v
                        .strip_prefix('%')
                        .and_then(|v| v.strip_suffix("fastbytes"))
                    {
                        assert_eq!(serial, format!("{id}fast"));
                        assert_eq!(parallel, format!("{id}slow"));
                        break ("bytes", serial.to_string(), parallel.to_string());
                    }
                    if let Some(id) = mode
                        .strip_suffix("_pairmode")
                        .and_then(|s| s.strip_prefix('%'))
                    {
                        assert_eq!(serial, format!("{id}_linear"));
                        assert_eq!(parallel, format!("{id}_wrap"));
                        let (_, fallback) = func.split_once(&format!("\n{parallel}:\n")).unwrap();
                        let (body, _) = fallback.split_once(&format!("\n{serial}:\n")).unwrap();
                        assert!(body.contains("_windows(ptr %st, ptr %mem, i32 "));
                        break ("pairs", serial.to_string(), parallel.to_string());
                    }
                    // The names the emitters give the two copies.
                    let kind = [
                        ("range", "_serial", "_ordinary"),
                        ("spill", "check", "slow"),
                        ("x87", "serialfast", "sharedfast"),
                        ("fild", "read", "rest"),
                        ("copy", "read", "done"),
                        ("strcmp", "compare", "resume"),
                        ("wordscan", "wordscan", "wordscandone"),
                        ("window", "cached", "ordered"),
                        ("frame", "_scoped", "_ordered"),
                        ("rows", "_rows", "_ordered"),
                        ("product", "linear", "ordered"),
                    ]
                    .into_iter()
                    .find(|(_, s, p)| {
                        serial
                            .strip_suffix(s)
                            .is_some_and(|id| parallel.strip_suffix(p) == Some(id))
                    });
                    let (kind, ..) = kind.unwrap_or_else(|| panic!("the wrong way round: {l}"));
                    break (kind, serial.to_string(), parallel.to_string());
                }
                let (def, rhs) = l.split_once(" = ").unwrap_or((l, ""));
                if rhs.starts_with(&format!("select i1 {v}, i32 ")) {
                    if mode == "%exchange_mode" {
                        let load = rhs
                            .strip_prefix(&format!("select i1 {v}, i32 %next_word, i32 "))
                            .and_then(|s| s.strip_suffix(", !tc.exchange !{}"))
                            .expect("only serial guests can select the carried word");
                        assert!(func.contains(&format!("{load} = load i32, ptr ")));
                        assert!(func.contains(&format!(
                            "%next_word = select i1 %have_word, i32 %last_word, i32 {load}"
                        )));
                        break ("exchange", String::new(), String::new());
                    }
                    if mode.contains("_repeat") {
                        assert!(
                            rhs.starts_with(&format!("select i1 {v}, i32 1, i32 %")),
                            "{l}"
                        );
                        break ("repeat", String::new(), String::new());
                    }
                    assert!(rhs.ends_with(", i32 0"), "parallel guests skip words: {l}");
                    break ("words", String::new(), String::new());
                }
                assert!(rhs.starts_with("and i1 "), "{v} is used in {l}");
                v = def;
            };
            found.push(Site {
                kind,
                serial,
                parallel,
                func,
            });
        }
    }
    let loads = ll.matches("ptr @tcir_parallel").count();
    assert_eq!(found.len(), loads, "a use of @tcir_parallel not seen here");
    found
}

/// How many mode tests of `kind` the module has, each with volatile guest accesses in the
/// parallel copy, every scalar one, and fewer in the serial one.
pub(crate) fn copies(ll: &str, kind: &str) -> usize {
    let sites: Vec<_> = sites(ll).into_iter().filter(|s| s.kind == kind).collect();
    for s in &sites {
        let (serial, parallel) = match kind {
            "range" => (s.block(&s.serial), s.block(&s.parallel)),
            "spill" => {
                let fast = s.serial.strip_suffix("check").unwrap().to_string() + "fast";
                (
                    s.between(&fast, &format!("{fast}backdone")),
                    s.between(&s.parallel, &fast),
                )
            }
            "window" => {
                let end = s.serial.strip_suffix("cached").unwrap().to_string() + "end";
                (
                    s.between(&s.serial, &end),
                    s.between(&s.parallel, &s.serial),
                )
            }
            "product" => {
                let copy = |l: &str| s.between(l, &format!("{l}done"));
                (copy(&s.serial), copy(&s.parallel))
            }
            "x87" => {
                let copy =
                    |l: &str| s.between(l, &(l.strip_suffix("fast").unwrap().to_string() + "done"));
                (copy(&s.serial), copy(&s.parallel))
            }
            _ => panic!("{kind} has no copies"),
        };
        for access in ["load ", "store "] {
            let guest = |l: &&str| l.contains(access) && l.contains("!tbaa !4");
            for l in parallel.lines().filter(guest) {
                assert!(l.contains(" volatile "), "{kind}, the parallel copy: {l}");
            }
        }
        // An x87 loop may keep some accesses volatile for reasons of its own.
        let kept = |t: &str| t.matches(" volatile ").count();
        assert!(
            kept(parallel) > kept(serial),
            "{kind}\nserial:\n{serial}\nparallel:\n{parallel}"
        );
    }
    sites.len()
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
mod page {
    use iced_x86::code_asm::*;

    use crate::tests_exec::case;
    use crate::tests_tcexec_fns::{DATA, Hooks, check_ir, fun};

    unsafe extern "C" {
        fn mprotect(a: *mut std::ffi::c_void, len: usize, prot: std::ffi::c_int)
        -> std::ffi::c_int;
    }

    #[test]
    fn byte_pair_compare_stops_before_guard_page() {
        use crate::tests_tcexec_ranges::byte_pair_compare;
        const PAGE: u32 = 0x20_0000;
        check_ir(
            "byte_pair_compare_stops_before_guard_page",
            vec![byte_pair_compare(0)],
            24,
            &Hooks {
                prep: &|k, ctx| {
                    let base = ctx.memory.base_ptr() as usize;
                    let guard = (base + PAGE as usize) & !4095;
                    let end = (guard - base) as u32 - 1;
                    // Stop before, during, or after one or two vector probes.
                    let n = [0, 1, 2, 17, 18, 36][k / 4];
                    let (x, y) = if k % 4 < 2 {
                        (end - n, DATA)
                    } else {
                        (DATA, end - n)
                    };
                    ctx.cpu.regs.edi = x;
                    ctx.cpu.regs.esi = y;
                    for i in 0..=n {
                        let byte = u8::from(i != n);
                        ctx.memory.write::<u8>(x + i, byte);
                        ctx.memory.write::<u8>(y + i, byte);
                    }
                    assert_eq!(unsafe { mprotect(guard as *mut _, 4096, 0) }, 0);
                },
                ..Hooks::none()
            },
            false,
            |ll| assert!(super::sites(ll).iter().any(|s| s.kind == "strcmp")),
        );
    }

    #[test]
    fn word_scan_stops_before_guard_page() {
        const PAGE: u32 = 0x20_0000;
        let (name, code) = case("word scan near a page boundary", |a| {
            let mut again = a.create_label();
            a.mov(ecx, esi)?;
            a.set_label(&mut again)?;
            a.mov(eax, dword_ptr(ecx))?;
            a.add(ecx, 4)?;
            a.test(eax, eax)?;
            a.je(again)?;
            a.xor(ebx, ebx)?;
            a.ret()
        });
        check_ir(
            "word_scan_stops_before_guard_page",
            vec![fun(&name, code, vec![])],
            2,
            &Hooks {
                prep: &|_, ctx| {
                    let end = ctx.memory.base_ptr() as usize + PAGE as usize;
                    let host = end & !4095;
                    assert!(end - host <= 16);
                    // One scalar word, a complete vector, then four scalar
                    // words. A second vector would touch the guard page.
                    let first = PAGE - 68;
                    for i in 0..13 {
                        ctx.memory.write::<u32>(first + 4 * i, u32::from(i == 12));
                    }
                    ctx.cpu.regs.esi = first;
                    assert_eq!(unsafe { mprotect(host as *mut _, 4096, 0) }, 0);
                },
                ..Hooks::none()
            },
            false,
            |ll| assert!(super::sites(ll).iter().any(|s| s.kind == "wordscan")),
        );
    }

    /// The words scan (llvm_scan.rs pair_prefix) reads ahead only within the first input's guest
    /// page: the page after the match may be unreadable, where the guest's own loop never gets.
    #[test]
    fn a_words_scan_stays_in_its_page() {
        // Past the 1 MiB the harness resets between runs, so the page can stay unreadable.
        const PAGE: u32 = 0x20_0000;
        let (name, code) = case("a match just before an unreadable page", |a| {
            let mut head = a.create_label();
            let mut latch = a.create_label();
            let mut hit = a.create_label();
            a.mov(ecx, esi)?;
            a.mov(edx, edi)?;
            a.set_label(&mut head)?;
            a.cmp(dword_ptr(ecx), 0)?;
            a.je(latch)?;
            a.cmp(dword_ptr(edx), 0)?;
            a.jne(hit)?;
            a.set_label(&mut latch)?;
            a.inc(eax)?;
            a.add(ecx, 4)?;
            a.add(edx, 4)?;
            a.cmp(eax, ebx)?;
            a.jle(head)?;
            a.ret()?;
            a.set_label(&mut hit)?;
            a.xor(ebx, ebx)?;
            a.ret()
        });
        check_ir(
            "a_words_scan_stays_in_its_page",
            vec![fun(&name, code, vec![])],
            2,
            &Hooks {
                prep: &|_, ctx| {
                    // The host page that holds the guest page's end. The guest's memory starts 16
                    // bytes into a host page (malloc's header), so that host page starts 16 bytes
                    // before the end: the words below stop short of it.
                    let end = ctx.memory.base_ptr() as usize + PAGE as usize;
                    let host = end & !4095;
                    assert!(end - host <= 16, "the guest starts {} in", end - host);
                    // 24 words to the page's end: one vector, then the scalar loop, which stops at
                    // the match in word 19. A second vector would read the unreadable page.
                    let first = PAGE - 24 * 4;
                    for i in 0..20 {
                        ctx.memory.write::<u32>(first + 4 * i, u32::from(i == 19));
                        ctx.memory.write::<u32>(DATA + 4 * i, u32::from(i == 19));
                    }
                    ctx.cpu.regs.eax = 0;
                    ctx.cpu.regs.ebx = 1000;
                    ctx.cpu.regs.esi = first;
                    ctx.cpu.regs.edi = DATA;
                    assert_eq!(unsafe { mprotect(host as *mut _, 4096, 0) }, 0, "mprotect");
                },
                oracle: &|_, _, c, _| {
                    if c.regs[0] == 19 {
                        vec![]
                    } else {
                        vec![format!("eax {}, want the match at 19", c.regs[0])]
                    }
                },
            },
            false,
            |ll| assert!(super::sites(ll).iter().any(|s| s.kind == "words"), "{ll}"),
        );
    }
}
