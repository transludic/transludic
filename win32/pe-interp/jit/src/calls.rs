//! The form of a call between translated functions (deusex-web ticket 3023): a guest register is
//! a host register, a return is a host return. The one place that knows how each target does it.
//!
//! A function's *body* takes the eight guest registers, the state pointer, the base of guest
//! memory and the pc to enter at; it returns the eight, where it left (exit_kind.rs's kind and
//! pc) and an f64 for an x87 result. LLVM has no convention that says so for every target, so
//! each has a `Row`: the convention, the order of the arguments, and how the kind and pc travel.
//! Everything else that emits calls asks the row for text and never tests the target.
//!
//! - x86-64: `x86_regcallcc` has eleven integer registers each way, all of them used here. With
//!   "no_callee_saved_registers" the callee owes its caller nothing, so the state pointer and the
//!   memory base are handed back as results in the registers they came in.
//! - ARM64: `preserve_nonecc` likewise saves nothing, but returns eight integers at most: a ninth
//!   sends all of them through memory. The kind and pc use the upper halves of two of the eight.
//!   Its arguments start at x20; six unused ones put the eight in w0-w7, where the results are.
//! - wasm32: values in locals. Multiple results need the experimental-mv ABI, which only the
//!   modules tc writes are compiled with: nothing Rust calls may have a body's type.

use runtime::exit_kind::{EXIT_KEPT, EXIT_RET, KINDS};

use crate::ir;

/// The guest registers in the IR's order (ir::Op::Param, runtime `Regs`), which is the order
/// `Args` and `Results` have; the names are those of a body's parameters.
pub const REGS: [&str; 8] = ["eax", "ecx", "edx", "ebx", "esi", "edi", "esp", "ebp"];
const EDI: usize = 5;
const ESP: usize = ir::P_ESP as usize;
/// Which of `REGS` is each argument and result, in turn: x86's own numbering. It decides the
/// host registers, so ESP gets one that addresses memory without an extra byte on x86-64.
const ORDER: [usize; 8] = [0, 1, 2, 3, ESP, 7, 4, EDI];
/// Packed, a kind other than RET is this and its number: no small number a wild return went to
/// reads as a kind.
const PACKED: u32 = 0x8000_0000;

/// Argument types of a register-form body with state/mem/pc trailing (x86-64, wasm32).
const REG_PARAMS_TRAILING: &[&str] = &[
    "i32", "i32", "i32", "i32", "i32", "i32", "i32", "i32", "ptr", "ptr", "i32",
];

/// Argument types of a register-form body with state/mem/pc and 6 unused i64s leading (ARM64).
const REG_PARAMS_LEADING6: &[&str] = &[
    "ptr", "ptr", "i32", "i64", "i64", "i64", "i64", "i64", "i64", "i32", "i32", "i32", "i32",
    "i32", "i32", "i32", "i32",
];

/// How a body is called and returns on one target.
#[derive(Debug, PartialEq)]
pub struct Row {
    /// The architecture, as in the target triple.
    pub arch: &'static str,
    /// The calling convention's keyword, and the attribute a body and each call of one has (a
    /// trap's panic unwinds through bodies, so none is nounwind).
    convention: &'static str,
    attribute: &'static str,
    /// The state pointer, the memory base and the pc come before the eight, followed by this
    /// many unused i64.
    leading: Option<usize>,
    /// The callee returns the state pointer and the memory base too.
    returns_state: bool,
    /// The kind and pc travel in the upper halves of ESP and EDI, not in a word of their own.
    packed: bool,
    /// Entries other than the function's start have a body of their own (`tm_X`); else its one
    /// body (`tr_X`) takes any. And the section that one goes in, away from the code that runs
    /// first.
    pub mid_apart: bool,
    pub mid_section: &'static str,
    /// What opt and llc need beside the generated crate's own arguments: features, and an ABI.
    pub features: &'static str,
    pub abi: Option<&'static str>,
    /// Whether calls and tail jumps check `Context::depth` against `@tcir_max_depth` and refuse
    /// with `EXIT_UNWIND`. True on wasm32 (fixed browser stack) and explicit checked-depth rows;
    /// false on native x86-64/ARM64 where `Context::host_stack_floor` bounds host stack nesting
    /// (unwinding outer frames to the trampoline only if the host stack actually runs out) and
    /// attention is polled at loop headers and call-graph cycle cuts.
    pub depth_checked: bool,
    /// Whether ordinary call return addresses stay enterable in `K` (kept.rs). False on native
    /// unchecked rows (ordinary calls stay live; a rare refusal at `host_stack_floor` unwinds
    /// outer frames and resumes dropped return addresses via the interpreter, eliminating ~98% of
    /// `tm_`), and false on wasm32 (which keeps outermost loop headers and recursive-function
    /// return entries instead). True only on explicit finite-depth checked rows (`X86_64_CHECKED`).
    pub resumes_at_returns: bool,
}

pub const X86_64: Row = Row {
    arch: "x86_64",
    convention: "x86_regcallcc",
    attribute: " \"no_callee_saved_registers\"",
    leading: None,
    returns_state: true,
    packed: false,
    mid_apart: true,
    mid_section: " section \".text.unlikely.mid\"",
    features: "",
    abi: None,
    depth_checked: false,
    resumes_at_returns: false,
};

/// x86-64 register form with per-call depth counter and refused exits preserved (for finite
/// `THESEUS_MAX_DEPTH` / `ucdiff` / explicit depth-bound tests).
pub const X86_64_CHECKED: Row = Row {
    depth_checked: true,
    resumes_at_returns: true,
    ..X86_64
};

/// x86-64 register form with shared-mid dispatch (`mid_apart: false`, matching `WASM32`'s
/// `@tr_`/`internal @tm_` layout) so tests can execute wasm-style shared/split bodies natively.
#[cfg(test)]
pub const X86_64_SHARED: Row = Row {
    mid_apart: false,
    ..X86_64
};

pub const ARM64: Row = Row {
    arch: "aarch64",
    convention: "preserve_nonecc",
    attribute: "",
    leading: Some(6),
    returns_state: false,
    packed: true,
    mid_apart: true,
    mid_section: "",
    features: "",
    abi: None,
    depth_checked: false,
    resumes_at_returns: false,
};

pub const WASM32: Row = Row {
    arch: "wasm32",
    convention: "",
    attribute: "",
    leading: None,
    returns_state: false,
    packed: false,
    mid_apart: false,
    mid_section: "",
    features: "+multivalue,+tail-call",
    abi: Some("experimental-mv"),
    depth_checked: true,
    resumes_at_returns: false,
};

pub const ROWS: [&Row; 3] = [&X86_64, &ARM64, &WASM32];

/// What a body is called with, each an operand of its LLVM type (i32, or ptr).
pub struct Args<'a> {
    pub regs: [&'a str; 8],
    pub st: &'a str,
    pub mem: &'a str,
    pub pc: &'a str,
}

/// How the caller goes on.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum How {
    /// It uses the results.
    Call,
    /// As `Call`, from a function of the C convention: LLVM 21.1.8 crashes making a tail call
    /// there, so it is told not to.
    FromC,
    /// It is done: the callee returns to the caller's caller, in no more host stack.
    Jump,
}

/// The values a call came back with (`Row::results`).
pub struct Results {
    pub regs: [String; 8],
    /// The state pointer and memory base to go on with.
    pub st: String,
    pub mem: String,
    pub fp: String,
}

/// Where a body leaves to.
pub struct Leave<'a> {
    pub kind: u32,
    /// The pc, an i32 operand.
    pub pc: &'a str,
}

fn space(s: &str) -> String {
    if s.is_empty() {
        String::new()
    } else {
        format!("{s} ")
    }
}

impl Row {
    /// The row of a target triple, None for a target tc's bodies aren't built for.
    pub fn of(triple: &str) -> Option<&'static Row> {
        let arch = triple.split('-').next().unwrap_or_default();
        let arch = if arch == "arm64" { "aarch64" } else { arch };
        ROWS.into_iter().find(|r| r.arch == arch)
    }

    /// Whether a callee hands back the state pointer and the memory base.
    pub fn returns_state(&self) -> bool {
        self.returns_state
    }

    /// Whether the exit kind and pc are packed in the upper halves of ESP and EDI.
    pub fn packed(&self) -> bool {
        self.packed
    }

    /// The LLVM parameter types of a body call or definition for this row.
    pub fn param_types(&self) -> &'static [&'static str] {
        match self.leading {
            None => REG_PARAMS_TRAILING,
            Some(6) => REG_PARAMS_LEADING6,
            Some(n) => panic!("unsupported leading parameter count {n}"),
        }
    }

    /// Whether this target uses the shared `@tcir_enter` / `@tr_via` / `@tr_via_iat` entry model
    /// (native x86-64 and ARM64 register-form bodies, omitting per-function `t_X` wrappers).
    pub fn native_shared_entry(&self) -> bool {
        self.arch == "x86_64" || self.arch == "aarch64"
    }

    /// Whether guest register `r` comes back with something in its upper half. Only these are
    /// i64: a value a function never touched would need its upper half cleared to be one.
    fn wide(&self, r: usize) -> bool {
        self.packed && (r == ESP || r == EDI)
    }

    fn gpr(&self, r: usize) -> &'static str {
        if self.wide(r) { "i64" } else { "i32" }
    }

    /// The type of a body's result.
    pub fn result(&self) -> String {
        let mut t = ORDER.map(|r| self.gpr(r)).to_vec();
        if self.returns_state {
            t.extend(["ptr", "ptr"]);
        }
        if !self.packed {
            t.push("i64");
        }
        t.push("double");
        format!("{{ {} }}", t.join(", "))
    }

    /// The index of the state pointer, the word and the f64 in the result.
    fn at(&self) -> (usize, usize, usize) {
        let word = if self.returns_state { 10 } else { 8 };
        let fp = if self.packed { word } else { word + 1 };
        (8, word, fp)
    }

    fn list(&self, regs: [&str; 8], state: [&str; 3], unused: &str) -> String {
        let types = self.param_types();
        let mut ops: Vec<String> = Vec::with_capacity(types.len());
        match self.leading {
            Some(n) => {
                ops.extend(state.into_iter().map(str::to_string));
                ops.extend((0..n).map(|k| match unused {
                    "%" => format!(" %unused{k}"),
                    u => u.to_string(),
                }));
                ops.extend(ORDER.map(|k| regs[k].to_string()));
            }
            None => {
                ops.extend(ORDER.map(|k| regs[k].to_string()));
                ops.extend(state.into_iter().map(str::to_string));
            }
        }
        assert_eq!(types.len(), ops.len());
        types
            .iter()
            .zip(ops)
            .map(|(ty, op)| format!("{ty}{op}"))
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// `declare` of the body `name`.
    pub fn declare(&self, name: &str) -> String {
        let vis = if self.native_shared_entry() {
            "hidden"
        } else {
            "dso_local"
        };
        format!(
            "declare {vis} {}{} @{name}({}){}\n",
            space(self.convention),
            self.result(),
            self.list([""; 8], ["", "", ""], ""),
            self.attribute,
        )
    }

    /// The first line of the body `name`: its parameters are %eax..%edi, %st, %mem, %pc_in.
    /// External linkage always: with a local one LLVM drops arguments and moves the rest to
    /// other registers.
    pub fn define(&self, name: &str) -> String {
        self.define_as(name, "", "")
    }

    /// `define` with a linkage (a trailing space included) and further attributes (a leading
    /// one). Native unchecked rows add `"probe-stack"="inline-asm"` so any frame larger than a
    /// page probes downward instead of jumping over the stack guard.
    pub fn define_as(&self, name: &str, linkage: &str, more: &str) -> String {
        let linkage =
            if (linkage.is_empty() || linkage == "dso_local ") && self.native_shared_entry() {
                "hidden "
            } else {
                linkage
            };
        let regs = REGS.map(|r| format!(" %{r}"));
        let probe = if !self.depth_checked {
            " \"probe-stack\"=\"inline-asm\""
        } else {
            ""
        };
        // LLVM saves RBP around a call that clobbers it (`"no_callee_saved_registers"`) with
        // `pushq %rbp` plus an 8-byte alignment pad. With `"probe-stack"="inline-asm"`, that
        // padding is a pseudo-instruction expanded only in prologues, so around calls it emits
        // nothing — leaving RSP 8 mod 16 before `callq` and corrupting DWARF CFA. Any frame
        // pointer in an x86-64 register body (dynamic 32-byte realignment for AVX2 256-bit
        // temporaries, or `-frame-pointer=all` / `-frame-pointer=non-leaf`) triggers this fault.
        // All tc allocas are <= 16-byte aligned, so `"no-realign-stack"` + `"frame-pointer"="none"`
        // keeps 16-byte RSP and valid CFI while spilling 256-bit YMM values with unaligned
        // `vmovups`/`vmovdqu` and ignoring `-frame-pointer=*` on register bodies.
        let no_realign = if self.arch == "x86_64" {
            " \"no-realign-stack\" \"frame-pointer\"=\"none\""
        } else {
            ""
        };
        format!(
            "define {linkage}{}{} @{name}({}){}{probe}{no_realign}{more} {{\n",
            space(self.convention),
            self.result(),
            self.list(
                regs.each_ref().map(|r| r.as_str()),
                [" %st", " %mem", " %pc_in"],
                "%",
            ),
            self.attribute,
        )
    }

    /// Call `callee` (`@name` or a pointer). `Jump` includes the return.
    pub fn call(&self, tag: &str, how: How, callee: &str, a: &Args) -> String {
        let regs = a.regs.map(|r| format!(" {r}"));
        let state = [
            format!(" {}", a.st),
            format!(" {}", a.mem),
            format!(" {}", a.pc),
        ];
        let args = self.list(
            regs.each_ref().map(|r| r.as_str()),
            state.each_ref().map(|s| s.as_str()),
            " poison",
        );
        let marker = match how {
            How::Call => "",
            How::FromC => "notail ",
            How::Jump => "musttail ",
        };
        let ty = self.result();
        let mut s = format!(
            "  %{tag} = {marker}call {}{ty} {callee}({args}){}\n",
            space(self.convention),
            self.attribute
        );
        if how == How::Jump {
            s += &format!("  ret {ty} %{tag}\n");
        }
        s
    }

    /// Take the result %`tag` of `call` apart, for a caller whose own state pointer and memory
    /// base are `st` and `mem`.
    pub fn results(&self, tag: &str, st: &str, mem: &str) -> (String, Results) {
        let ty = self.result();
        let mut s = String::new();
        let mut take = |k: usize, name: &str| {
            s += &format!("  %{tag}{name} = extractvalue {ty} %{tag}, {k}\n");
            format!("%{tag}{name}")
        };
        let mut regs: [String; 8] = Default::default();
        for (k, r) in ORDER.into_iter().enumerate() {
            regs[r] = take(k, &[if self.wide(r) { "x_" } else { "" }, REGS[r]].concat());
        }
        let (state, word, fp) = self.at();
        let (st, mem) = if self.returns_state {
            (take(state, "st"), take(state + 1, "mem"))
        } else {
            (st.to_string(), mem.to_string())
        };
        let fp = take(fp, "fp");
        if self.packed {
            for r in [ESP, EDI] {
                let name = REGS[r];
                s += &format!("  %{tag}{name} = trunc i64 {} to i32\n", regs[r]);
                regs[r] = format!("%{tag}{name}");
            }
            s += &format!("  %{tag}word = lshr i64 %{tag}x_esp, 32\n");
        } else {
            take(word, "word");
        }
        (s, Results { regs, st, mem, fp })
    }

    /// After `results`: `%{tag}here` is whether the callee returned normally (`word == 0`).
    pub fn returned(&self, tag: &str) -> String {
        // Normal return is 0 in the word (and 0 in ESP's upper half when packed).
        format!("  %{tag}here = icmp eq i64 %{tag}word, 0\n")
    }

    /// After `results`: the kind and pc the callee left with, i32 `%{tag}kind` and `%{tag}pc`.
    fn left(&self, tag: &str) -> String {
        if !self.packed {
            return format!(
                "  %{tag}k = lshr i64 %{tag}word, 32\n  %{tag}kind = trunc i64 %{tag}k to i32\n  %{tag}pc = trunc i64 %{tag}word to i32\n"
            );
        }
        format!(
            "  %{tag}w = trunc i64 %{tag}word to i32
  %{tag}n = xor i32 %{tag}w, {}
  %{tag}not = icmp ult i32 %{tag}n, {KINDS}
  %{tag}kind = select i1 %{tag}not, i32 %{tag}n, i32 {EXIT_RET}
  %{tag}o64 = lshr i64 %{tag}x_edi, 32
  %{tag}o = trunc i64 %{tag}o64 to i32
  %{tag}pc = select i1 %{tag}not, i32 %{tag}o, i32 %{tag}w\n",
            PACKED as i32
        )
    }

    /// After `results`: `kind << 32 | pc`, what a wrapper returns to Rust: i64 `%{tag}w64`.
    pub fn word(&self, tag: &str) -> String {
        if !self.packed {
            return format!("  %{tag}w64 = add i64 %{tag}word, 0\n");
        }
        self.left(tag)
            + &format!(
                "  %{tag}k64 = zext i32 %{tag}kind to i64\n  %{tag}kh = shl i64 %{tag}k64, 32\n  %{tag}pc64 = zext i32 %{tag}pc to i64\n  %{tag}w64 = or i64 %{tag}kh, %{tag}pc64\n"
            )
    }

    /// Leave a body on a normal return: word 0 (no popped address in the word).
    pub fn ret_normal(&self, tag: &str, a: &Args, fp: &str) -> String {
        if self.packed {
            return self.pack(tag, a, None, None, fp);
        }
        let regs = a.regs.map(str::to_string);
        self.build(tag, a, &regs, Some("0"), fp)
    }

    /// Leave a body: the eight, the state pointer and memory base it holds, an f64 operand.
    pub fn ret(&self, tag: &str, a: &Args, to: &Leave, fp: &str) -> String {
        assert_ne!(to.kind, EXIT_KEPT, "a body has no such exit");
        let mut s = format!("  %{tag}zpc = zext i32 {} to i64\n", to.pc);
        if self.packed {
            s += &format!("  %{tag}hpc = shl i64 %{tag}zpc, 32\n");
            let pc = format!("%{tag}hpc");
            return if to.kind == EXIT_RET {
                s + &self.pack(tag, a, Some(&pc), None, fp)
            } else {
                let kind = u64::from(PACKED | to.kind) << 32;
                s + &self.pack(tag, a, Some(&(kind as i64).to_string()), Some(&pc), fp)
            };
        }
        let word = if to.kind == EXIT_RET {
            format!("%{tag}zpc")
        } else {
            let kind = u64::from(to.kind) << 32;
            s += &format!("  %{tag}word = or i64 %{tag}zpc, {kind}\n");
            format!("%{tag}word")
        };
        let regs = a.regs.map(str::to_string);
        s + &self.build(tag, a, &regs, Some(&word), fp)
    }

    /// Leave a body with a word that is known when it runs, `kind << 32 | pc`, an i64 operand.
    pub fn ret_word(&self, tag: &str, a: &Args, word: &str, fp: &str) -> String {
        if !self.packed {
            let regs = a.regs.map(str::to_string);
            return self.build(tag, a, &regs, Some(word), fp);
        }
        let kinds = (u64::from(PACKED) << 32) as i64;
        let s = format!(
            "  %{tag}hpc = shl i64 {word}, 32
  %{tag}hk = and i64 {word}, -4294967296
  %{tag}ret = icmp eq i64 %{tag}hk, 0
  %{tag}pk = or i64 %{tag}hk, {kinds}
  %{tag}up = select i1 %{tag}ret, i64 %{tag}hpc, i64 %{tag}pk\n"
        );
        // The pc in EDI's half too: nobody looks at it after a RET.
        let (up, pc) = (format!("%{tag}up"), format!("%{tag}hpc"));
        s + &self.pack(tag, a, Some(&up), Some(&pc), fp)
    }

    /// The return of a packed word: `esp` and `edi` are the upper halves of those registers,
    /// each an i64 with nothing in its lower half.
    fn pack(&self, tag: &str, a: &Args, esp: Option<&str>, edi: Option<&str>, fp: &str) -> String {
        let mut s = String::new();
        let mut regs = a.regs.map(str::to_string);
        for (r, high) in [(ESP, esp), (EDI, edi)] {
            let name = REGS[r];
            s += &format!("  %{tag}z{name} = zext i32 {} to i64\n", regs[r]);
            regs[r] = format!("%{tag}z{name}");
            if let Some(high) = high {
                s += &format!("  %{tag}h{name} = or i64 {}, {high}\n", regs[r]);
                regs[r] = format!("%{tag}h{name}");
            }
        }
        s + &self.build(tag, a, &regs, None, fp)
    }

    fn build(
        &self,
        tag: &str,
        a: &Args,
        regs: &[String; 8],
        word: Option<&str>,
        fp: &str,
    ) -> String {
        let ty = self.result();
        let mut s = String::new();
        let mut last = "poison".to_string();
        let mut n = 0;
        let mut put = |t: &str, v: &str| {
            s += &format!("  %{tag}r{n} = insertvalue {ty} {last}, {t} {v}, {n}\n");
            last = format!("%{tag}r{n}");
            n += 1;
        };
        for r in ORDER {
            put(self.gpr(r), &regs[r]);
        }
        if self.returns_state {
            put("ptr", a.st);
            put("ptr", a.mem);
        }
        if let Some(word) = word {
            put("i64", word);
        }
        put("double", fp);
        s + &format!("  ret {ty} {last}\n")
    }
}
