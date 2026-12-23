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
        self.from(&format!("b{to}"))
    }

    /// The text from label `at` to the next block.
    fn from(&self, at: &str) -> &str {
        let (_, rest) = self.func.split_once(&format!("\n{at}:\n")).unwrap();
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
                    // The names the emitters give the two copies.
                    let kind = [
                        ("range", "_serial", "_ordinary"),
                        ("spill", "check", "slow"),
                        ("x87", "serialfast", "sharedfast"),
                        ("copy", "read", "done"),
                        ("wordscan", "wordscan", "wordscandone"),
                        ("window", "cached", "ordered"),
                        ("frame", "_scoped", "_ordered"),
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
    accesses(ll, kind).len()
}

/// `copies`' checks; the guest loads and stores in each parallel copy.
pub(crate) fn accesses(ll: &str, kind: &str) -> Vec<(usize, usize)> {
    let mut found = Vec::new();
    for s in sites(ll).into_iter().filter(|s| s.kind == kind) {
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
            "frame" => (s.from(&s.serial), s.between(&s.parallel, &s.serial)),
            _ => panic!("{kind} has no copies"),
        };
        let [loads, stores] = ["load ", "store "].map(|access| {
            let guest = |l: &&str| l.contains(access) && l.contains("!tbaa !4");
            let of = parallel.lines().filter(guest);
            of.inspect(|l| assert!(l.contains(" volatile "), "{kind}, the parallel copy: {l}"))
                .count()
        });
        found.push((loads, stores));
        // An x87 loop may keep some accesses volatile for reasons of its own.
        let kept = |t: &str| t.matches(" volatile ").count();
        assert!(
            kept(parallel) > kept(serial),
            "{kind}\nserial:\n{serial}\nparallel:\n{parallel}"
        );
    }
    found
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
mod page {
    use std::collections::BTreeSet;
    use std::ffi::{c_int, c_void};

    use iced_x86::code_asm::*;
    use runtime::{CPU, Context, Memory};

    use crate::tests_exec::case;
    use crate::tests_tcexec_fns::{CODE, DATA, DONE, STACK, load, lower_leaf, stubs};
    use crate::{ir, llvm};

    unsafe extern "C" {
        fn mmap(
            a: *mut c_void,
            len: usize,
            prot: c_int,
            flags: c_int,
            fd: c_int,
            at: i64,
        ) -> *mut c_void;
        fn mprotect(a: *mut c_void, len: usize, prot: c_int) -> c_int;
        fn munmap(a: *mut c_void, len: usize) -> c_int;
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
    /// The guest's memory here is a mapping of its own, so that each of its pages is a host page
    /// wherever it lands: `Memory`'s starts where the allocator puts it (deusex-web issue 2936).
    #[test]
    fn a_words_scan_stays_in_its_page() {
        /// The end of the readable guest pages.
        const END: u32 = 0x10_0000;
        const PAGE: usize = 4096;
        const READ_WRITE: c_int = 1 | 2;
        const PRIVATE_ANONYMOUS: c_int = 2 | 0x20;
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
        let region = lower_leaf(CODE, code);
        let ll = llvm::module_tc(&[&region], &|_| None);
        assert!(super::sites(&ll).iter().any(|s| s.kind == "words"), "{ll}");
        let Some(m) = load(
            &ll,
            &stubs(&BTreeSet::new()),
            "words_scan_page",
            &[region.pc],
        ) else {
            return;
        };
        let len = END as usize + PAGE;
        let base = unsafe {
            mmap(
                std::ptr::null_mut(),
                len,
                READ_WRITE,
                PRIVATE_ANONYMOUS,
                -1,
                0,
            )
        };
        assert_ne!(base as isize, -1, "mmap");
        let end = unsafe { base.byte_add(END as usize) };
        assert_eq!(end as usize & (PAGE - 1), 0);
        assert_eq!(unsafe { mprotect(end, PAGE, 0) }, 0, "mprotect");
        let write = |at: u32, v: u32| {
            assert!(at <= END - 4);
            unsafe {
                base.byte_add(at as usize)
                    .cast::<u32>()
                    .write_unaligned(v.to_le())
            };
        };
        // 24 words to the page's end: one vector, then the scalar loop, which stops at the match
        // in word 19. A second vector would read the unreadable page.
        let first = END - 24 * 4;
        for i in 0..20 {
            write(first + 4 * i, u32::from(i == 19));
            write(DATA + 4 * i, u32::from(i == 19));
        }
        write(STACK, DONE);
        // Only its registers are used: the guest's memory is the mapping.
        let mut ctx = Context::new(CPU::default(), 0, 0, Memory::leak_new(1 << 20), &[], &[]);
        for parallel in [0, 1] {
            unsafe { *m.parallel = parallel };
            ctx.cpu = CPU::default();
            let r = &mut ctx.cpu.regs;
            (r.eax, r.ebx, r.esi, r.edi, r.esp) = (0, 1000, first, DATA, STACK);
            let st = unsafe {
                (&raw mut ctx)
                    .cast::<u8>()
                    .add(std::mem::offset_of!(Context, cpu))
            };
            let x = unsafe { (m.fns[0])(st, base.cast(), CODE) };
            assert_eq!(((x >> 32) as u32, x as u32), (ir::EXIT_RET, DONE), "{name}");
            let r = &ctx.cpu.regs;
            assert_eq!((r.eax, r.ebx), (19, 0), "{name}, parallel {parallel}");
        }
        assert_eq!(unsafe { munmap(base, len) }, 0, "munmap");
    }
}
