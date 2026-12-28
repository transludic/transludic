//! tc IR mode: whole functions lowered into the JIT's region IR (front.rs `tcfn`) and compiled
//! by its LLVM back end (llvm.rs `module_tc`). Functions that IR mode refuses run in the
//! interpreter unless `--strict-ir` / `TC_IR_STRICT=1` is set, and tc lists why in
//! `<crate>/ir/unlowered.txt` (`<crate>/ir/lowered.txt` the others). The crate's `build.rs`
//! (written here) compiles `<crate>/ir/*.ll` with rustup's llvm-tools and links them.
//!
//! `TC_IR_ADDR=wrap` keeps every guest address a 32-bit wrapping sum; `=check` emits that and
//! the flat form and traps where they differ (`flat_addresses`).
//! `TC_IR_PE_FLAGS=abi` opts into the ABI PE calling convention. Only use it for programs that do
//! not pass flags across normal calls and returns.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write as _;

use anyhow::Result;
use iced_x86::{FlowControl, Mnemonic};

use super::CodeGen;
use super::func::{self, Func, Partition};
use crate::layout::Layout;
use crate::{Block, IP, front, ir, llvm, write_if_changed};

/// Rust-mode-only environment variables that are refused aloud so recipes or scripts cannot
/// silently believe a retired check or toggle still ran.
pub(crate) const RETIRED_RUST_ENV: &[&str] = &[
    "TC_IR_SKIP",
    "TC_ABI",
    "TC_CMP",
    "TC_REGMASK",
    "TC_INNER_LOOPS",
    "TC_LIFT",
    "TC_LIFT_MAX_RELOADS",
    "TC_LIFT_RANGE",
    "TC_LIFT_WHY",
    "TC_STRUCT",
    "TC_STRUCT_RANGE",
    "TC_STRUCT_TRACE",
    "TC_STRUCT_WHY",
];

/// Validate compatibility env vars (`TC_IR`, `RETIRED_RUST_ENV`, `TC_KEEP_FUNCS`, `TC_HOOK`):
/// IR mode is unconditional. Unset, empty, or `TC_IR=all` are accepted for compatibility with
/// existing recipes; any other `TC_IR` value, any non-empty retired Rust-mode var, non-empty
/// `TC_KEEP_FUNCS`, or malformed `TC_HOOK` errors cleanly.
pub fn check_ir_env() -> Result<()> {
    check_ir_env_with(|k| std::env::var(k).ok())
}

pub(crate) fn check_ir_env_with(var: impl Fn(&str) -> Option<String>) -> Result<()> {
    if let Some(v) = var("TC_IR").filter(|v| !v.is_empty())
        && v != "all"
    {
        anyhow::bail!("TC_IR={v}: Rust mode has been removed; unset TC_IR or set TC_IR=all");
    }
    for &name in RETIRED_RUST_ENV {
        if var(name).is_some_and(|v| !v.is_empty()) {
            anyhow::bail!(
                "{name}: Rust mode has been removed; this setting is no longer supported"
            );
        }
    }
    if var("TC_KEEP_FUNCS").is_some_and(|v| !v.is_empty()) {
        anyhow::bail!("TC_KEEP_FUNCS: not in IR mode yet, ticket 3395");
    }
    if let Some(v) = var("TC_HOOK") {
        func::parse_hook_list(&v).map_err(anyhow::Error::msg)?;
    }
    Ok(())
}

/// An address list (`TC_IR_STEP`): hex addresses (with `0x` or without), one per line;
/// `#` starts a comment. The error names the line.
pub(super) fn parse_list(text: &str) -> Result<HashSet<u32>, String> {
    text.lines()
        .map(|l| l.split('#').next().unwrap_or("").trim())
        .filter(|l| !l.is_empty())
        .map(|l| {
            let h = l.trim_start_matches("0x");
            u32::from_str_radix(h, 16).map_err(|e| format!("{l}: {e}"))
        })
        .collect()
}

pub(super) fn read_list(path: &str) -> HashSet<u32> {
    let text = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("TC_IR list {path}: {e}"));
    parse_list(&text).unwrap_or_else(|e| panic!("TC_IR list {path}: {e}"))
}

/// Whole-module blockers that IR mode does not support: 64-bit code (uses `tcir_long`),
/// call profiles, `--trace`, and `TC_FOLD_LOW` on flat DOS (32-bit Windows supports
/// `TC_FOLD_LOW` in IR mode via `llvm::Addresses::Folded`, #2855).
#[derive(Clone, Copy, Default)]
pub(super) struct IrBlockers {
    pub long: bool,
    pub call_profile: bool,
    pub trace: bool,
    pub fold_low: bool,
}

/// Whether a 32-bit module has no whole-module IR blocker.
#[cfg(test)]
pub(super) fn ir_allowed(b: IrBlockers) -> bool {
    !(b.long || b.call_profile || b.trace || b.fold_low)
}

/// Error message when a 32-bit module asks for an option IR mode does not support.
pub(super) fn kept_out(b: IrBlockers) -> Option<String> {
    let why = [
        ("a call profile", b.call_profile),
        ("--trace", b.trace),
        ("TC_FOLD_LOW", b.fold_low),
    ];
    let why: Vec<&str> = why.iter().filter(|w| w.1).map(|w| w.0).collect();
    (!b.long && !why.is_empty()).then(|| {
        format!(
            "tc IR does not support {}: Rust mode has been removed",
            why.join(", ")
        )
    })
}

/// The `runtime::ir_mode_check!(...)` line emitted into generated IR modules so the runtime
/// build refuses any ABI, `guest-fold`, `tso-atomic`, `vga_planar`, or `null_page_check` mismatch.
fn ir_mode_check_line(dos: bool, vga_planar: bool, folded: bool, ir_has_tso: bool) -> String {
    let prefix = match (dos, vga_planar, folded, ir_has_tso) {
        (true, true, _, _) => "dos planar ",
        (true, false, _, _) => "dos ",
        (false, _, true, true) => "fold tso ",
        (false, _, true, false) => "fold ",
        (false, _, false, true) => "tso ",
        (false, _, false, false) => "",
    };
    format!(
        "runtime::ir_mode_check!({prefix}{});",
        runtime::exit_kind::ABI
    )
}

/// Under the PE call convention arithmetic flags are dead at CALL/RET and
/// DF must be clear (func::SPILL_DF). Use a known clear word there. Keep
/// the real flags on jumps, guards, exceptions, and split-function edges.
/// This is opt-in because assembly helpers can return a result in CF.
pub(super) fn pe_call_flags(r: &mut ir::Region) {
    use ir::{EXIT_RET, Op, P_FLAGS, Target, V};
    if r.split {
        return;
    }
    for b in &mut r.blocks {
        let Some(mut last) = b.ops.pop() else {
            continue;
        };
        let flags = match &mut last {
            Op::Call(c) => Some(&mut c.exit.state[P_FLAGS as usize]),
            Op::Br(Target::Out(x)) if x.kind == EXIT_RET => Some(&mut x.state[P_FLAGS as usize]),
            _ => None,
        };
        if let Some(flags) = flags {
            *flags = b
                .ops
                .iter()
                .position(|op| matches!(op, Op::Const(0)))
                .unwrap_or_else(|| {
                    b.ops.push(Op::Const(0));
                    b.ops.len() - 1
                }) as V;
        }
        b.ops.push(last);
    }
}

/// The form of the module's guest addresses with a small constant (theseus-jit
/// llvm_ranges.rs guest_ptr has the rule). Flat needs a Windows image with nothing in the
/// first or the last 64 KiB of the address space: the runtime places nothing there, so the
/// only way in is the image itself (Windows would refuse or move one based below 64 KiB;
/// tc loads it where it asks). `var` is TC_IR_ADDR: `wrap` asks for the wrapping form,
/// `check` emits both and traps where they differ.
pub(super) fn flat_addresses(
    module: &crate::Module,
    mappings: &[runtime::Mapping],
    var: Option<&str>,
) -> llvm::Addresses {
    const EDGE: u64 = 64 << 10;
    let form = match var {
        None => llvm::Addresses::Flat,
        Some("wrap") => return llvm::Addresses::Wrapping,
        Some("check") => llvm::Addresses::Checked,
        Some(v) => panic!("TC_IR_ADDR={v}: expected wrap or check"),
    };
    // A DOS program's first 64 KiB are memory it uses (the interrupt vectors, the BIOS data
    // area at 0x400), so a sum that wraps into them has to reach them. 64-bit addresses don't
    // wrap at 4 GiB at all.
    if !module.is_windows() || module.is_flat_dos() || module.bitness() != 32 {
        return llvm::Addresses::Wrapping;
    }
    let clear = mappings.iter().all(|m| {
        let end = u64::from(m.addr) + u64::from(m.size);
        // load_pe's own reservation of the null page.
        (m.addr == 0 && end <= EDGE && !m.section)
            || (u64::from(m.addr) >= EDGE && end <= (1 << 32) - EDGE)
    });
    if clear {
        form
    } else {
        log::warn!(
            "tc IR: a mapping in the first or last 64 KiB: guest addresses keep the wrapping form"
        );
        llvm::Addresses::Wrapping
    }
}

/// Whether an import (`dll`, `func`) can change memory page protections, write across
/// read-only mappings, or resolve an API dynamically. Imports by ordinal of `kernel32` or
/// `ntdll` count too since their ordinal may be `VirtualProtect` or `WriteProcessMemory`.
fn import_may_virtual_protect(dll: &str, func: &str) -> bool {
    let stem = dll.rsplit_once('.').map_or(dll, |(s, _)| s);
    let is_ordinal = func
        .strip_prefix("ordinal")
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
    if is_ordinal && (stem.eq_ignore_ascii_case("kernel32") || stem.eq_ignore_ascii_case("ntdll")) {
        return true;
    }
    [
        "VirtualProtect",
        "VirtualProtectEx",
        "NtProtectVirtualMemory",
        "ZwProtectVirtualMemory",
        "WriteProcessMemory",
        "NtWriteVirtualMemory",
        "ZwWriteVirtualMemory",
        "GetProcAddress",
        "LoadLibraryA",
        "LoadLibraryW",
        "LoadLibraryExA",
        "LoadLibraryExW",
        "LdrGetProcedureAddress",
        "LdrLoadDll",
    ]
    .iter()
    .any(|api| func.eq_ignore_ascii_case(api))
}

/// Whether this PE module or any module in the layout imports an API that can change memory
/// page protections, write read-only memory, or resolve one dynamically. Without any of these
/// (in a non-SMC 32-bit EXE), read-only PE sections cannot be modified at run time.
fn may_virtual_protect(m: &crate::WindowsModule, layout: Option<&Layout>) -> bool {
    m.imports
        .iter()
        .any(|imp| import_may_virtual_protect(&imp.dll, &imp.func))
        || layout.is_some_and(|l| {
            l.modules.iter().any(|lm| {
                lm.imports
                    .iter()
                    .any(|(dll, func)| import_may_virtual_protect(dll, func))
            })
        })
}

/// Provably immutable guest address ranges of a 32-bit Windows EXE (non-writable mapped PE
/// sections minus headers, relocations, writable/SMC ranges, and IAT slots). Empty for DOS,
/// 64-bit, DLL, SMC, or programs where any module imports protection-changing, cross-write,
/// dynamic-lookup, or kernel32/ntdll ordinal APIs.
pub(super) fn readonly_ranges(
    module: &crate::Module,
    mappings: &[runtime::Mapping],
    smc: bool,
    layout: Option<&Layout>,
) -> Vec<std::ops::Range<u32>> {
    let crate::Module::Windows(m) = module else {
        return Vec::new();
    };
    if m.flat_dos || m.bits != 32 || m.is_dll || smc || may_virtual_protect(m, layout) {
        return Vec::new();
    }
    let img_end = m.image_base.saturating_add(m.image_size);
    let mut ranges: Vec<std::ops::Range<u32>> = mappings
        .iter()
        .filter(|map| map.section && map.size > 0)
        .filter_map(|map| {
            let start = map.addr.max(m.image_base);
            let end = map.addr.saturating_add(map.size).min(img_end);
            (start < end).then_some(start..end)
        })
        .collect();
    let mut excluded: Vec<std::ops::Range<u32>> = m.writable.clone();
    if !m.headers.is_empty() {
        excluded.push(m.headers.clone());
    }
    if !m.reloc_dir.is_empty() {
        excluded.push(m.reloc_dir.clone());
    }
    for imp in &m.imports {
        let end = imp.iat_addr.saturating_add(4);
        if imp.iat_addr < end {
            excluded.push(imp.iat_addr..end);
        }
    }
    for ex in excluded {
        let mut next = Vec::with_capacity(ranges.len());
        for r in ranges {
            if ex.end <= r.start || ex.start >= r.end {
                next.push(r);
            } else {
                if r.start < ex.start {
                    next.push(r.start..ex.start);
                }
                if ex.end < r.end {
                    next.push(ex.end..r.end);
                }
            }
        }
        ranges = next;
    }
    ranges.sort_by_key(|r| (r.start, r.end));
    let mut merged: Vec<std::ops::Range<u32>> = Vec::with_capacity(ranges.len());
    for r in ranges {
        if let Some(last) = merged.last_mut()
            && r.start <= last.end
        {
            last.end = last.end.max(r.end);
        } else {
            merged.push(r);
        }
    }
    merged
}

/// One module's IR functions and the report.
#[derive(Default)]
pub struct Ir {
    pub depths: HashMap<u32, HashMap<u32, usize>>,
    pub regions: Vec<ir::Region>,
    /// entry, blocks, instructions
    pub lowered: Vec<(u32, usize, usize)>,
    /// entry, why, the instruction (address, mnemonic)
    pub unlowered: Vec<(u32, &'static str, Option<(u32, Mnemonic)>)>,
    /// For the unlowered ones the front end refused: every refused mnemonic (distinct, sorted).
    pub blockers: HashMap<u32, Vec<String>>,
    /// With loop barriers: ir/loops.txt's lines (looplist.rs).
    pub loops: String,
    /// The instructions left to an interpreter step (tcir_steps.rs).
    pub steps: Vec<super::tcir_steps::Site>,
    /// The blocks whose address is taken (State::taken).
    pub taken: Vec<u32>,
}

impl Ir {
    /// The log's first line for a module: how many functions were lowered, and why not the others.
    pub(super) fn summary(&self) -> String {
        let mut why: BTreeMap<&str, usize> = BTreeMap::new();
        for (_, w, _) in &self.unlowered {
            *why.entry(w).or_default() += 1;
        }
        format!(
            "tc IR: {} of {} functions lowered; refused: {why:?}",
            self.lowered.len(),
            self.lowered.len() + self.unlowered.len()
        )
    }
}

/// The instructions tc lowers to the IR (with front::supported(), the front end's gate, which the
/// JIT shares): only mnemonics a tc-mode executed test runs (theseus-jit tests_tcexec*.rs: the
/// compiled function against the interpreter). A form the JIT lowers is tc's only once such a
/// test covers it; until then the function stays Rust ("no tc test"), so a new JIT lowering
/// never reaches tc untested (issue 2592: the JIT's scalar doubles did, on the JIT's state
/// layout). ir_tc_allowlist (codegen tests.rs) fails on a mnemonic front::supported() admits
/// that is neither here nor in JIT_ONLY.
pub(super) fn tc_supported(m: Mnemonic) -> bool {
    use Mnemonic::*;
    matches!(
        m,
        Aaa | Aad
            | Aam
            | Aas
            | Adc
            | Add
            | Addpd
            | Addps
            | Addsd
            | Addss
            | Addsubpd
            | Addsubps
            | And
            | Andnpd
            | Andnps
            | Andpd
            | Andps
            | Bsf
            | Bsr
            | Bt
            | Btc
            | Btr
            | Bts
            | Call
            | Cbw
            | Cdq
            | Clc
            | Cld
            | Cli
            | Cmc
            | Cmova
            | Cmovae
            | Cmovb
            | Cmovbe
            | Cmove
            | Cmovg
            | Cmovge
            | Cmovl
            | Cmovle
            | Cmovne
            | Cmovno
            | Cmovnp
            | Cmovns
            | Cmovo
            | Cmovp
            | Cmovs
            | Cmp
            | Cmppd
            | Cmpps
            | Cmpsb
            | Cmpsd
            | Cmpss
            | Cmpsw
            | Cmpxchg
            | Cmpxchg8b
            | Comisd
            | Comiss
            | Cpuid
            | Cvtdq2pd
            | Cvtdq2ps
            | Cvtpd2dq
            | Cvtpd2ps
            | Cvtpi2ps
            | Cvtps2dq
            | Cvtps2pd
            | Cvtps2pi
            | Cvtsd2si
            | Cvtsd2ss
            | Cvtsi2sd
            | Cvtsi2ss
            | Cvtss2sd
            | Cvtss2si
            | Cvttpd2dq
            | Cvttps2dq
            | Cvttps2pi
            | Cvttsd2si
            | Cvttss2si
            | Cwd
            | Cwde
            | Daa
            | Das
            | Dec
            | Div
            | Divpd
            | Divps
            | Divsd
            | Divss
            | Emms
            | Enter
            | F2xm1
            | Fabs
            | Fadd
            | Faddp
            | Fchs
            | Fcmovb
            | Fcmovbe
            | Fcmove
            | Fcmovnb
            | Fcmovnbe
            | Fcmovne
            | Fcmovnu
            | Fcmovu
            | Fcom
            | Fcomi
            | Fcomip
            | Fcomp
            | Fcompp
            | Fcos
            | Fdiv
            | Fdivp
            | Fdivr
            | Fdivrp
            | Femms
            | Ffree
            | Fiadd
            | Ficom
            | Ficomp
            | Fidiv
            | Fidivr
            | Fild
            | Fimul
            | Fincstp
            | Fist
            | Fistp
            | Fisttp
            | Fisub
            | Fisubr
            | Fld
            | Fld1
            | Fldcw
            | Fldenv
            | Fldl2e
            | Fldl2t
            | Fldlg2
            | Fldln2
            | Fldpi
            | Fldz
            | Fmul
            | Fmulp
            | Fnclex
            | Fninit
            | Fnop
            | Fnsave
            | Fnstcw
            | Fnstenv
            | Fnstsw
            | Fpatan
            | Fprem
            | Fprem1
            | Fptan
            | Frndint
            | Frstor
            | Fsave
            | Fscale
            | Fsin
            | Fsincos
            | Fsqrt
            | Fst
            | Fstenv
            | Fstp
            | Fsub
            | Fsubp
            | Fsubr
            | Fsubrp
            | Ftst
            | Fucom
            | Fucomi
            | Fucomip
            | Fucomp
            | Fucompp
            | Fxam
            | Fxch
            | Fxrstor
            | Fxsave
            | Fyl2x
            | Fyl2xp1
            | Haddpd
            | Haddps
            | Hsubpd
            | Hsubps
            | Idiv
            | Imul
            | In
            | Inc
            | Int
            | Int3
            | Ja
            | Jb
            | Jbe
            | Je
            | Jcxz
            | Jecxz
            | Jmp
            | Jne
            | Lahf
            | Lddqu
            | Ldmxcsr
            | Lds
            | Lea
            | Leave
            | Les
            | Lfence
            | Lfs
            | Lgs
            | Lodsb
            | Lodsd
            | Lodsw
            | Loop
            | Loope
            | Loopne
            | Lss
            | Maskmovdqu
            | Maskmovq
            | Maxpd
            | Maxps
            | Maxsd
            | Maxss
            | Mfence
            | Minpd
            | Minps
            | Minsd
            | Minss
            | Mov
            | Movapd
            | Movaps
            | Movd
            | Movddup
            | Movdq2q
            | Movdqa
            | Movdqu
            | Movhlps
            | Movhpd
            | Movhps
            | Movlhps
            | Movlpd
            | Movlps
            | Movmskpd
            | Movmskps
            | Movntdq
            | Movntpd
            | Movntps
            | Movntq
            | Movq
            | Movq2dq
            | Movsb
            | Movsd
            | Movshdup
            | Movsldup
            | Movss
            | Movsw
            | Movsx
            | Movupd
            | Movups
            | Movzx
            | Mul
            | Mulpd
            | Mulps
            | Mulsd
            | Mulss
            | Neg
            | Nop
            | Not
            | Or
            | Out
            | Orpd
            | Orps
            | Packssdw
            | Packsswb
            | Packuswb
            | Paddb
            | Paddd
            | Paddq
            | Paddsb
            | Paddsw
            | Paddusb
            | Paddusw
            | Paddw
            | Pand
            | Pandn
            | Pause
            | Pavgb
            | Pavgw
            | Pcmpeqb
            | Pcmpeqd
            | Pcmpeqw
            | Pcmpgtb
            | Pcmpgtd
            | Pcmpgtw
            | Pextrw
            | Pinsrw
            | Pmaddwd
            | Pmaxsw
            | Pmaxub
            | Pminsw
            | Pminub
            | Pmovmskb
            | Pmulhuw
            | Pmulhw
            | Pmullw
            | Pmuludq
            | Pop
            | Popa
            | Popad
            | Popfd
            | Por
            | Prefetch
            | Prefetchnta
            | Prefetcht0
            | Prefetcht1
            | Prefetcht2
            | Prefetchw
            | Psadbw
            | Pshufd
            | Pshufhw
            | Pshuflw
            | Pshufw
            | Pslld
            | Pslldq
            | Psllq
            | Psllw
            | Psrad
            | Psraw
            | Psrld
            | Psrldq
            | Psrlq
            | Psrlw
            | Psubb
            | Psubd
            | Psubq
            | Psubsb
            | Psubsw
            | Psubusb
            | Psubusw
            | Psubw
            | Punpckhbw
            | Punpckhdq
            | Punpckhqdq
            | Punpckhwd
            | Punpcklbw
            | Punpckldq
            | Punpcklqdq
            | Punpcklwd
            | Push
            | Pusha
            | Pushad
            | Pushfd
            | Pxor
            | Rcpps
            | Rcpss
            | Rcl
            | Rcr
            | Rdtsc
            | Ret
            | Retf
            | Rol
            | Ror
            | Rsqrtps
            | Rsqrtss
            | Sahf
            | Sal
            | Sar
            | Sbb
            | Scasb
            | Scasd
            | Scasw
            | Seta
            | Setae
            | Setb
            | Setbe
            | Sete
            | Setg
            | Setge
            | Setl
            | Setle
            | Setne
            | Setno
            | Setnp
            | Setns
            | Seto
            | Setp
            | Sets
            | Sfence
            | Shl
            | Shld
            | Shr
            | Shrd
            | Shufpd
            | Shufps
            | Sqrtpd
            | Sqrtps
            | Sqrtsd
            | Sqrtss
            | Stc
            | Std
            | Sti
            | Stmxcsr
            | Stosb
            | Stosd
            | Stosw
            | Sub
            | Subpd
            | Subps
            | Subsd
            | Subss
            | Test
            | Tzcnt
            | Ucomisd
            | Ucomiss
            | Ud2
            | Unpckhpd
            | Unpckhps
            | Unpcklpd
            | Unpcklps
            | Wait
            | Xadd
            | Xchg
            | Xlatb
            | Xor
            | Xorpd
            | Xorps
            // irx87 (2444): the remaining x87 and MMX/SSE2 forms (tests_tcexec_native
            // tc_native_x87_more, tc_native_cvtpi_pd; tests_tcexec tc_movnti).
            | Movnti
            | Fstpnce
            | Ffreep
            | Fneni
            | Fndisi
            | Fdecstp
            | Fxtract
            | Fbld
            | Fbstp
            | Cvtpi2pd
            | Cvtpd2pi
            | Cvttpd2pi
            // jit tests_tcfn_bswap.
            | Bswap
            // jit tests_tcfn_pushfw.
            | Pushf
            | Popf
            // jit tests_tcfn_smsw.
            | Smsw
    )
}

/// Mnemonics front::supported() admits that tc refuses (the JIT lowers them; tc mode has no
/// test of them): a function with one stays Rust.
pub(super) const JIT_ONLY: &[Mnemonic] = &[];

/// `tc_supported` in a flat DOS module: the front end lowers these only there (front_dos.rs;
/// tests_tcexec_dos.rs has a test of each).
pub(super) fn tc_supported_dos(m: Mnemonic) -> bool {
    use Mnemonic::*;
    tc_supported(m)
        || matches!(
            m,
            Clts | Insb
                | Insd
                | Insw
                | Invd
                | Invlpg
                | Iretd
                | Lar
                | Lgdt
                | Lidt
                | Lldt
                | Lmsw
                | Lsl
                | Ltr
                | Outsb
                | Outsd
                | Outsw
                | Sgdt
                | Sidt
                | Sldt
                | Str
                | Wbinvd
        )
}

/// The addresses `r` has a self-modified code guard at (EXIT_GUARD), in order.
pub(super) fn guard_addrs(r: &ir::Region) -> std::collections::BTreeSet<u32> {
    let ops = r.blocks.iter().flat_map(|b| &b.ops);
    ops.filter_map(|op| match op {
        ir::Op::Br(ir::Target::Out(e)) | ir::Op::BrIf(_, ir::Target::Out(e))
            if e.kind == ir::EXIT_GUARD =>
        {
            Some(e.at)
        }
        _ => None,
    })
    .collect()
}

/// Instruction addresses in `r` whose exits correspond to Rust mode's `translation_gap`
/// (`EXIT_TRAP`, `EXIT_GUARD`, `EXIT_GAP`), for `coverage.map` `gap` tags.
pub(super) fn region_gap_addrs(r: &ir::Region) -> Vec<u32> {
    r.blocks
        .iter()
        .flat_map(|b| &b.ops)
        .filter_map(|op| match op {
            ir::Op::Br(ir::Target::Out(e)) | ir::Op::BrIf(_, ir::Target::Out(e))
                if matches!(e.kind, ir::EXIT_TRAP | ir::EXIT_GUARD | ir::EXIT_GAP) =>
            {
                Some(e.at)
            }
            _ => None,
        })
        .collect()
}

/// The first exit of `r` that would have the interpreter run this function's own code where
/// Rust mode runs it compiled (none, if the IR is at parity): an EXIT_NEXT or EXIT_JUMP to an
/// instruction inside one of its blocks (`code`: the function's blocks), where dispatch finds
/// no function and interprets, any EXIT_GAP (the interpreter running on; traps leave with
/// EXIT_TRAP, the interpreter's step in place), an EXIT_GUARD anywhere but at a site Rust mode
/// checks too (`checked`), or an EXIT_TRAP anywhere but a trap, retf or an instruction left to an
/// interpreter step (`stepped`). The exit's instruction and its mnemonic.
pub(super) fn interp_exit(
    r: &ir::Region,
    code: &[(u32, Vec<iced_x86::Instruction>)],
    checked: &HashSet<u32>,
    stepped: &HashSet<u32>,
) -> Option<(u32, Mnemonic)> {
    let mut mid = HashSet::new();
    let mut traps = stepped.clone();
    let mut mnem = HashMap::new();
    for (b, is) in code {
        for i in is {
            mnem.insert(i.ip32(), i.mnemonic());
            if i.ip32() != *b {
                mid.insert(i.ip32());
            }
            if front::tcfn::is_trap(i) || i.mnemonic() == Mnemonic::Retf {
                traps.insert(i.ip32());
            }
        }
    }
    for b in &r.blocks {
        for op in &b.ops {
            let e = match op {
                ir::Op::Br(ir::Target::Out(e)) | ir::Op::BrIf(_, ir::Target::Out(e)) => e,
                _ => continue,
            };
            let pc = match b.ops.get(e.pc as usize) {
                Some(ir::Op::Const(k)) => Some(*k),
                _ => None,
            };
            let bad = match (e.kind, pc) {
                (ir::EXIT_GAP, _) => true,
                (ir::EXIT_GUARD, p) => !p.is_some_and(|p| checked.contains(&p)),
                (ir::EXIT_TRAP, p) => !p.is_some_and(|p| traps.contains(&p)),
                (ir::EXIT_NEXT | ir::EXIT_JUMP, Some(p)) => mid.contains(&p),
                _ => false,
            };
            if bad {
                let m = mnem.get(&e.at).copied().unwrap_or(Mnemonic::INVALID);
                return Some((e.at, m));
            }
        }
    }
    None
}

/// For a chunk of a split function (Partition::split), the blocks of its sibling chunks, each
/// with the entry of the chunk it is in, and the whole function's entry. Rust mode's goto
/// returns such a block's address to the trampoline instead of entering the chunk (func.rs
/// goto); the IR leaves there with EXIT_CHUNK (front::Formed::with_chunks), which is the same
/// return in the module for every target and a tail call of the sibling in the x86-64 one
/// (theseus-jit llvm_chunk.rs). None: `entry` isn't a chunk.
pub(super) fn chunk_siblings(entry: u32, part: &Partition) -> Option<(HashMap<u32, u32>, u32)> {
    let &whole = part.split.get(&entry)?;
    let blocks = part
        .owner
        .iter()
        .filter(|&(_, o)| *o != entry && part.split.get(o) == Some(&whole))
        .map(|(&b, &o)| (b, o))
        .collect();
    Some((blocks, whole))
}

/// Whether `i` uses vector state IR mode doesn't take: SSE when Rust mode leaves it
/// untranslated (no tc --sse in 32-bit code), ldmxcsr and the like without an XMM operand too.
/// x87, MMX (Rust mode's codegen/mmx.rs, always) and translated SSE are lowered (llvm.rs
/// vec_copy: a tc function's locals).
pub(super) fn vector_unsupported(i: &iced_x86::Instruction) -> bool {
    !super::sse() && crate::steppable::is_sse(i)
}

/// Why `i` isn't lowered though the front end could: no executed test, or the JIT's only.
/// `dos`: in a flat DOS module.
pub(super) fn untested(i: &iced_x86::Instruction, dos: bool) -> Option<&'static str> {
    let m = i.mnemonic();
    let no = if dos {
        front::dos_lowers(i) && !tc_supported_dos(m)
    } else {
        front::supported(i) && !tc_supported(m)
    };
    no.then(|| {
        if JIT_ONLY.contains(&m) {
            "jit only"
        } else {
            "no tc test"
        }
    })
}

/// In a crate with IR functions translated without --target wasm: a build for a browser stops.
pub(super) const NOT_FOR_WASM: &str = "#[cfg(target_arch = \"wasm32\")]\ncompile_error!(\"this crate's LLVM IR wasn't translated for a browser: translate it with tc --target wasm\");";

/// While it lives, tc works on the function at this entry: a panic names it. An overflow's own
/// message has only the place in tc.
pub(super) struct At(pub &'static str, pub u32);

impl Drop for At {
    fn drop(&mut self) {
        if std::thread::panicking() {
            let At(what, pc) = self;
            eprintln!("tc IR: stopped {what} the function at {pc:#x}");
        }
    }
}

impl CodeGen<'_> {
    /// Lower `f` whole, or say why not.
    pub(super) fn try_ir(
        &self,
        f: &Func,
        part: &Partition,
        blocks: &HashMap<u32, Block>,
    ) -> std::result::Result<ir::Region, (&'static str, Option<(u32, Mnemonic)>)> {
        let _at = At("lowering", f.entry);
        let siblings = chunk_siblings(f.entry, part);
        let mut code: Vec<(u32, &[crate::Instr])> = Vec::new();
        for &b in &f.blocks {
            let Some(is) = blocks.get(&b).and_then(func::instrs) else {
                return Err(("builtin block", None));
            };
            if is.iter().any(|i| !matches!(i.ip, IP::Flat(_))) {
                return Err(("segmented code", None));
            }
            code.push((b, is));
        }
        // Left to an interpreter step (tcir_steps.rs): discovery ended a block at each, or the
        // step would come back to an address without compiled code.
        let stepped = self.stepped(&code);
        for (_, is) in &code {
            let inside = &is[..is.len().saturating_sub(1)];
            if let Some(i) = inside.iter().find(|i| stepped.contains(&i.iced.ip32())) {
                return Err((
                    "step inside a block",
                    Some((i.ip.to_addr(), i.iced.mnemonic())),
                ));
            }
        }
        // Jump tables: the front end branches to their known targets (front::Formed::jumps).
        let mut jumps: HashMap<u32, Vec<u32>> = HashMap::new();
        let mut incomplete_jumps: HashSet<u32> = HashSet::new();
        // Indirect jumps known to target non-context Windows imports (`jmp [iat]`).
        let mut import_jumps: HashSet<u32> = HashSet::new();
        // Direct branch targets leaving this function that aren't analyzed blocks or safe
        // Windows imports: keep all flags live for them.
        let mut unknown_jumps: HashSet<u32> = HashSet::new();
        // The spin checks, where Rust mode has them (gen_func_block_code): none in a flat DOS
        // module; a read-only self-loop's every time round, then func::spin_heads'.
        let dos = self.module.is_flat_dos();
        let mut spins: HashMap<u32, bool> = if func::spin_checks() && !dos {
            func::spin_heads(self.module, f, part, blocks)
        } else {
            HashMap::new()
        };
        let mut checks: HashMap<u32, Vec<front::ByteCheck>> = HashMap::new();
        let mut versions: HashMap<u32, front::Versions> = HashMap::new();
        for &(b, is) in &code {
            // Code the program rewrites (smc.rs): where Rust mode compares a site's bytes, so
            // does the IR (front::Formed::with_checks), other bytes running in the interpreter.
            // The variants Rust mode translates are compiled in too (with_versions).
            for (k, i) in is.iter().enumerate() {
                use super::smc::SiteEmit;
                let (site, n) = match self.smc_emit(is, k) {
                    SiteEmit::None => continue,
                    SiteEmit::Check(site) => (site, 0),
                    SiteEmit::Full(site, n) => (site, n),
                };
                // Left to an interpreter step, or a trap: that runs the bytes that are there.
                let step = |i: &crate::Instr| {
                    stepped.contains(&i.iced.ip32())
                        || front::tcfn::is_trap(&i.iced) && !(dos && front::dos_lowers(&i.iced))
                };
                if step(i) {
                    continue;
                }
                let c = self.smc_byte_checks(site, i.iced.ip32());
                if c.is_empty() {
                    continue;
                }
                checks.insert(i.iced.ip32(), c);
                // The code after a step isn't the site's block's: other versions are interpreted.
                if is.iter().skip(k).take(n).any(step) {
                    continue;
                }
                let Some(mut v) = self.smc_versions(site, i, n, |to| f.blocks.contains(&to)) else {
                    continue;
                };
                if n != 0 {
                    // A version the IR can't take is interpreted, as other bytes are.
                    // (`n == 0` is a branch-retarget SMC site lowered directly via `e.terminate`.)
                    v.other.retain(|o| {
                        let mut prev = None;
                        let ok = o.instrs.iter().all(|i| {
                            let p = prev.replace(i);
                            if dos {
                                front::dos_lowers(i) && super::tcir_steps::lowered(i, p, true)
                            } else {
                                front::supported(i) && super::tcir_steps::lowered(i, p, false)
                            }
                        });
                        if !ok {
                            log::info!("smc: a version of {:x} is interpreted", site.start);
                        }
                        ok
                    });
                }
                if !v.other.is_empty() {
                    versions.insert(i.iced.ip32(), v);
                }
            }
            let left = &stepped;
            let kept = || is.iter().filter(move |i| !left.contains(&i.iced.ip32()));
            if let Some(i) = kept().find(|i| vector_unsupported(&i.iced)) {
                return Err(("mmx/sse", Some((i.ip.to_addr(), i.iced.mnemonic()))));
            }
            if let Some((i, why)) = kept().find_map(|i| Some((i, untested(&i.iced, dos)?))) {
                return Err((why, Some((i.ip.to_addr(), i.iced.mnemonic()))));
            }
            let Some(last) = is.last() else { continue };
            let at = last.ip.to_addr();
            if part.incomplete_jumps.contains(&at) {
                incomplete_jumps.insert(at);
            }
            if let Some(ts) = part.jump_targets.get(&at) {
                // R9 / H214: an indirect-jump edge to a target NOT in `f.blocks` that belongs to
                // another function's unkept block must go through the runtime dispatcher instead
                // of handing an unkept constant PC to `kept.need`. Targets already in `f.blocks`
                // are emitted as local branches inside `f` and must NOT be dropped (otherwise a
                // non-owner sharing a switch block dispatches every case to a dropped entry).
                let whole = |e: u32| part.split.get(&e).copied().unwrap_or(e);
                let my_whole = whole(f.entry);
                let mut filtered = Vec::with_capacity(ts.len());
                let mut dropped_unkept = false;
                for &t in ts {
                    let other_fn = !f.blocks.contains(&t)
                        && part.owner.get(&t).is_some_and(|&o| whole(o) != my_whole);
                    let unkept_other = other_fn
                        && (self.kept.as_ref().is_some_and(|k| !k.keeps(t))
                            || self.wasm_kept.as_ref().is_some_and(|k| !k.keeps(t)));
                    if unkept_other {
                        dropped_unkept = true;
                    } else {
                        filtered.push(t);
                    }
                }
                if dropped_unkept {
                    incomplete_jumps.insert(at);
                }
                jumps.insert(at, filtered);
            } else if !dos
                && last.iced.flow_control() == FlowControl::IndirectBranch
                && let Some(name) = last.hint.as_deref()
                && super::regmask::builtin_writes(name) != super::regmask::ALL
                && !func::returns_twice(name)
            {
                import_jumps.insert(last.ip.to_addr());
            }
            if !dos {
                let (succs, _) = func::edges(is, &part.jump_targets);
                for t in succs {
                    if !f.blocks.contains(&t) && !part.owner.contains_key(&t) {
                        let safe_builtin = match func::resolve_call(blocks, t) {
                            func::CallTarget::Builtin(name) => {
                                super::regmask::builtin_writes(name) != super::regmask::ALL
                                    && !func::returns_twice(name)
                            }
                            func::CallTarget::Code(_) => false,
                        };
                        if !safe_builtin {
                            unknown_jumps.insert(t);
                        }
                    }
                }
            }
            // Rust mode's spin_wait() self-loop (gen_func_block_code).
            if !dos
                && last.iced.flow_control() == FlowControl::ConditionalBranch
                && func::near_target(&last.iced) == Some(b)
                && last.iced.next_ip32() != b
                && super::frame::is_spin_wait(is[..is.len() - 1].iter().map(|i| &i.iced))
            {
                spins.insert(b, true);
            }
        }
        // The loop barriers, where Rust mode has them (gen_block: none in a flat DOS module,
        // then func::barrier_heads').
        let barriers = if func::loop_barriers() && !dos {
            func::barrier_heads(self.module, f, part, blocks)
        } else {
            HashSet::new()
        };
        // Rust mode reads a patchable instruction's displacement and immediate from the code
        // bytes at run time (smc_offsets: a writable section's, detect_smc's patched ones); so
        // does the IR (front::Formed::with_patched).
        let mut patched = HashMap::new();
        for (_, is) in &code {
            for i in is.iter() {
                let Some(co) = self.smc_offsets(&i.iced) else {
                    continue;
                };
                patched.insert(i.iced.ip32(), front::Patched::of(&co));
            }
        }
        let iced: Vec<(u32, Vec<iced_x86::Instruction>)> = code
            .iter()
            .map(|(b, is)| (*b, is.iter().map(|i| i.iced).collect()))
            .collect();
        let refs: Vec<(u32, &[iced_x86::Instruction])> =
            iced.iter().map(|(b, v)| (*b, &v[..])).collect();
        let formed = if dos {
            // ds's base counts in every chunk of a split function that loads ds.
            let whole = part.split.get(&f.entry);
            let ds_moves = part.funcs.iter().any(|g| {
                (g.entry == f.entry || whole.is_some() && part.split.get(&g.entry) == whole)
                    && func::loads_ds(g, blocks)
            });
            front::tcfn::form_dos_steps(f.entry, &refs, ds_moves, stepped).map(|x| {
                x.with_due(func::loop_heads(f, part, blocks))
                    .with_vga_planar(self.vga_planar)
            })
        } else {
            front::tcfn::form_steps(f.entry, &refs, stepped)
        };
        let formed = formed
            .map_err(|e| (e.why, Some((e.at, e.mnemonic))))?
            .with_jumps(jumps)
            .with_incomplete_jumps(incomplete_jumps)
            .with_spins(spins)
            .with_barriers(barriers.clone())
            .with_atomics(self.atomics_on())
            .with_patched(patched)
            .with_checks(checks.clone())
            .with_versions(versions)
            .with_count(super::func::count_on());
        let formed = match &self.coverage {
            Some(cov) => formed.with_coverage(cov.ir_map(&f.blocks)),
            None => formed,
        };
        let formed = match &self.ir_call_flags {
            Some((entry, ret)) => {
                let owner = part.split.get(&f.entry).copied().unwrap_or(f.entry);
                let returns = ret.contains(&f.entry) || ret.contains(&owner);
                let mut reads: HashSet<u32> = entry.iter().copied().collect();
                reads.extend(&unknown_jumps);
                let pops: HashMap<u32, i32> = code
                    .iter()
                    .filter_map(|(_, is)| is.last())
                    .filter(|i| {
                        i.iced.flow_control() == iced_x86::FlowControl::Call
                            && i.iced.op_count() == 1
                            && i.iced.op0_kind() == iced_x86::OpKind::NearBranch32
                    })
                    .filter_map(|i| {
                        let t = i.iced.near_branch32();
                        Some((t, *self.ir_callee_pops.get(&t)?))
                    })
                    .collect();
                formed
                    .with_call_reads(reads, returns)
                    .with_tail_jumps(import_jumps)
                    .with_callee_pops(pops)
            }
            None => formed,
        };
        let formed = match &self.ir_af_flags {
            Some((af_entry, af_ret)) => {
                let owner = part.split.get(&f.entry).copied().unwrap_or(f.entry);
                let returns_af = af_ret.contains(&f.entry) || af_ret.contains(&owner);
                let mut af_reads: HashSet<u32> = af_entry.iter().copied().collect();
                // For a split chunk with an unresolved indirect jump, keep AF live across it if
                // any sibling chunk reads AF at entry.
                if let Some((sib_blocks, _)) = &siblings
                    && sib_blocks.keys().any(|pc| af_entry.contains(pc))
                {
                    af_reads.extend(&unknown_jumps);
                }
                formed.with_af_reads(af_reads, returns_af)
            }
            None => formed,
        };
        let formed = match siblings {
            Some((blocks, whole)) => formed.with_chunks(blocks, whole),
            None => formed,
        };
        // Rust mode's cpuid (misc.rs); 64-bit code's stays a fallback (cpuid64).
        let formed = if super::long_mode() {
            formed
        } else {
            formed.with_cpuid(super::sse())
        };
        let (mut r, st) = front::tcfn::lower(&formed);
        r.hooked = func::is_hooked(f.entry);
        if !dos && std::env::var("TC_IR_PE_FLAGS").as_deref() == Ok("abi") {
            pe_call_flags(&mut r);
        }
        if st.fallbacks != 0 {
            // The first instruction lowering left to the interpreter, for the report.
            let at = r
                .blocks
                .iter()
                .flat_map(|b| &b.ops)
                .find_map(|op| match op {
                    ir::Op::Fallback { k, .. } => formed.instrs.get(*k as usize),
                    _ => None,
                });
            return Err(("fallback", at.map(|i| (i.ip32(), i.mnemonic()))));
        }
        llvm::tc_check(&r).map_err(|_| ("tc_check", None))?;
        #[cfg(test)]
        if self.break_ir.contains(&f.entry) {
            r.blocks[0].ops.pop();
        }
        if let Err(why) = ir::verify(&r) {
            if self.wrong.borrow_mut().insert(f.entry) {
                log::error!("tc IR: the function at {:#x} is wrong: {why}", f.entry);
            }
            return Err(("verify", None));
        }
        // Every barrier head got its barrier (a head that isn't the start of one of the IR's
        // blocks would have none): else the function stays Rust.
        let barred: HashSet<u32> = r
            .blocks
            .iter()
            .filter(|b| b.ops.contains(&ir::Op::Barrier))
            .map(|b| b.pc)
            .collect();
        if barred != barriers {
            return Err(("loop barrier head", None));
        }
        // Every site guarded.
        let guarded = guard_addrs(&r);
        for (_, is) in &iced {
            if let Some(i) = is
                .iter()
                .find(|i| checks.contains_key(&i.ip32()) && !guarded.contains(&i.ip32()))
            {
                return Err(("smc site", Some((i.ip32(), i.mnemonic()))));
            }
        }
        let checked: HashSet<u32> = checks.keys().copied().collect();
        if let Some((at, m)) = interp_exit(&r, &iced, &checked, &formed.stepped) {
            return Err(("interpreter exit", Some((at, m))));
        }
        Ok(r)
    }

    /// tc's error if a lowered function broke an invariant of the IR (`ir::verify`). That is a
    /// fault in tc, never a reason to leave the function to Rust mode; each was logged with what
    /// is wrong. After the last function, so that all of them are named.
    pub(super) fn stop_if_wrong(&self) -> Result<()> {
        let wrong = self.wrong.borrow();
        if !wrong.is_empty() {
            let list: Vec<String> = wrong.iter().map(|pc| format!("{pc:x}")).collect();
            anyhow::bail!(
                "tc IR: {} functions break an invariant of the IR: {}",
                list.len(),
                list.join(" ")
            );
        }
        Ok(())
    }

    /// The module's lists in `<crate>/ir/`: what was lowered and what stayed in Rust mode, the
    /// interpreter steps, and in a 32-bit Windows program the flags read after calls. Written
    /// before anything that can stop tc with a module's faults.
    pub(super) fn write_lists(
        &self,
        outdir: &str,
        ir: &Ir,
        part: &Partition,
        blocks: &HashMap<u32, Block>,
    ) -> Result<()> {
        let dir = format!("{outdir}/ir");
        std::fs::create_dir_all(&dir)?;
        let mut lowered = String::from("# entry blocks instrs (tc IR mode)\n");
        for (e, b, n) in &ir.lowered {
            let _ = writeln!(lowered, "{e:x} {b} {n}");
        }
        write_if_changed(&format!("{dir}/lowered.txt"), lowered.as_bytes())?;
        let mut unl = String::from("# entry why at mnemonic (refused)\n");
        for (e, w, at) in &ir.unlowered {
            let _ = match at {
                Some((a, m)) => write!(unl, "{e:x} {w} {a:x} {m:?}"),
                None => write!(unl, "{e:x} {w} - -"),
            };
            if let Some(b) = ir.blockers.get(e) {
                let _ = write!(unl, " all={}", b.join(","));
            }
            unl.push('\n');
        }
        write_if_changed(&format!("{dir}/unlowered.txt"), unl.as_bytes())?;
        // With no steps, only its heading: a missing file is a module that wasn't IR mode's.
        let steps = super::tcir_steps::list(&ir.steps);
        write_if_changed(&format!("{dir}/steps.txt"), steps.as_bytes())?;
        if let crate::Module::Windows(module) = self.module
            && !module.flat_dos
        {
            let lowered: HashSet<u32> = ir.lowered.iter().map(|f| f.0).collect();
            let stops = ir.steps.iter();
            let stops = stops.filter(|s| s.kind == super::tcir_steps::Kind::Stops);
            let stops = stops.map(|s| s.func).collect();
            let ir_mode = |pc: &u32| lowered.contains(pc);
            let list = super::callflags::list(module, part, blocks, &ir_mode, &stops);
            write_if_changed(&format!("{dir}/flag-reads.txt"), list.as_bytes())?;
        }
        Ok(())
    }

    /// Every mnemonic the front end refuses in `f` (distinct, sorted; tc's coverage report).
    pub(super) fn ir_blockers(f: &Func, blocks: &HashMap<u32, Block>, dos: bool) -> Vec<String> {
        let code: Vec<(u32, Vec<iced_x86::Instruction>)> = f
            .blocks
            .iter()
            .filter_map(|b| {
                let is = blocks.get(b).and_then(func::instrs)?;
                Some((*b, is.iter().map(|i| i.iced).collect()))
            })
            .collect();
        let refs: Vec<(u32, &[iced_x86::Instruction])> =
            code.iter().map(|(b, v)| (*b, &v[..])).collect();
        let refused = if dos {
            let all = front::tcfn::blockers_dos(&refs);
            all.into_iter().map(|r| (r.why, r.mnemonic)).collect()
        } else {
            front::tcfn::blockers(&refs)
        };
        let mut v: Vec<String> = refused.into_iter().map(|(_, m)| format!("{m:?}")).collect();
        for (_, is) in &code {
            v.extend(
                is.iter()
                    .filter(|i| vector_unsupported(i))
                    .map(|i| format!("mmx/sse:{:?}", i.mnemonic())),
            );
        }
        v.sort();
        v.dedup();
        v
    }

    /// f_X for an IR function: Rust mode's depth check (gen_wrapper), then the compiled code.
    /// A chunk of a split function passes the whole function's entry to `enter`: only there do
    /// the flags start empty (a sibling's jump into a chunk can leave them live, which Rust
    /// mode's chunks take from the Context). A function that reads its caller's flags is entered
    /// with them (func::flag_modes' `entry`, which has all of callflags' `read`: that isn't
    /// known yet).
    pub(super) fn gen_ir_wrapper(&mut self, f: &Func, part: &Partition, leaf: bool) {
        let name = Self::func_name(f.entry);
        let whole = part.split.get(&f.entry).copied().unwrap_or(f.entry);
        let dos = self.module.is_flat_dos();
        let reads = (self.ir_call_flags.as_ref()).is_some_and(|(entry, _)| entry.contains(&whole));
        let flags = dos || reads;
        let enter = if dos {
            "enter_dos"
        } else if reads {
            "enter_with_flags"
        } else {
            "enter"
        };
        let body = if leaf && !flags && !part.split.contains_key(&f.entry) {
            format!("runtime::tcir::call_leaf(ctx, entry, {whole:#x}, t_{whole:x})")
        } else {
            format!(
                "if ctx.depth >= runtime::max_depth() {{ return entry; }} ctx.depth += 1; \
                 let r = runtime::tcir::{enter}(ctx, entry, {whole:#x}, t_{:x}); ctx.depth -= 1; r",
                f.entry
            )
        };
        let cfg = if dos {
            ""
        } else {
            "#[cfg(any(not(any(target_arch = \"x86_64\", target_arch = \"aarch64\")), tcir_checked_depth))]\n"
        };
        self.line(format!(
            "{cfg}unsafe extern \"C-unwind\" {{ fn t_{e:x}(st: *mut u8, mem: *mut u8, entry: u32) -> u64; }}\n\
             {cfg}pub fn {name}(ctx: &mut Context, entry: u32) -> u32 {{ {body} }}\n",
            e = f.entry
        ));
    }

    /// After the functions: the C entries IR code calls, `ir/*.ll`, the reports and build.rs.
    pub(super) fn finish_ir(
        &mut self,
        outdir: &str,
        ir: &Ir,
        part: &Partition,
        target: Option<super::Target>,
    ) -> Result<()> {
        let dir = format!("{outdir}/ir");
        if ir.regions.is_empty() {
            clear_ir(outdir);
            if !ir.unlowered.is_empty() {
                log::info!("{}", ir.summary());
            }
            return Ok(());
        }
        std::fs::create_dir_all(&dir)?;
        let dos = self.module.is_flat_dos();
        let vga_planar = dos && self.vga_planar;
        let available = |pc| part.owner.get(&pc) == Some(&pc);
        // A flat DOS module's functions pass their whole state, the flags too, through their
        // wrappers: no calls between compiled functions (llvm.rs module_tc_linked).
        let mut plan = if dos {
            llvm::Indirect::default()
        } else {
            llvm::Indirect::new(&ir.regions, &self.mem.bytes, available)
        };
        plan.vga_planar = vga_planar;
        if self.coverage.is_some() {
            let (_, _, _, hash) = self.coverage_meta(part);
            plan.cov_sym = Some(super::coverage::symbol(hash));
        }
        let folded = !dos && self.fold_low;
        plan.addresses = if folded {
            llvm::Addresses::Folded
        } else {
            flat_addresses(
                self.module,
                self.mem.mappings.vec(),
                std::env::var("TC_IR_ADDR").ok().as_deref(),
            )
        };
        let smc = self.layout.as_ref().is_some_and(|(l, i)| l.modules[*i].smc);
        let layout = self.layout.map(|(l, _)| l);
        plan.ro_ranges = readonly_ranges(self.module, self.mem.mappings.vec(), smc, layout);
        plan.depths = Some(&ir.depths);
        plan.wasm = target == Some(super::Target::Wasm);
        let tso_setting = parse_tso(std::env::var("TC_TSO").ok().as_deref());
        // H56/H57: Web never runs parallel threads and ARM64 takes turns by default, so emit
        // software TSO ordering (`@tcir_parallel`, `_st`/`_tso` copies, post-call flag reloads)
        // only when explicitly requested with `TC_TSO=on`.
        let ir_has_tso = !dos && matches!(tso_setting, TsoSetting::On);
        plan.tso = ir_has_tso;
        // What the code itself says of an indirect call's target, and over it a profile of
        // the program. Every target is compared at the call (below).
        let callbacks = llvm::Callbacks::new(if dos { &[] } else { &ir.regions[..] });
        let mut hints = callbacks.sites();
        hints.extend(self.call_guards.iter().map(|(&at, pcs)| (at, pcs.clone())));
        let profiled = if dos {
            BTreeMap::new()
        } else {
            // Calls between lowered functions pass the guest's registers in host registers on
            // x86-64 and in locals on wasm (jit llvm_body.rs, calls.rs). Other targets build the
            // portable modules, which keep them in the CPU state, until they have a row.
            plan.registers = Some(&crate::calls::X86_64);
            plan.bind_profile(&ir.regions, &hints, available)
        };
        // Collect statically resolved IAT import calls (`call [iat_addr]`) for verified direct
        // dispatch via `@tr_via_iat` on x86-64 (bypassing `Context::dispatch` hash lookup while
        // still comparing the runtime-loaded IAT word against its expected thunk PC).
        let mut iat_fns: Vec<String> = Vec::new();
        let mut iat_index: HashMap<String, u32> = HashMap::new();
        let mut use_layout_iat = false;
        if !dos && !self.iat_builtins.is_empty() {
            for r in &ir.regions {
                for b in &r.blocks {
                    let Some(ir::Op::Call(c)) = b.ops.last() else {
                        continue;
                    };
                    if let ir::Op::Load { size: 4, addr, .. } = b.ops[c.exit.pc as usize]
                        && let ir::Op::Const(iat_addr) = b.ops[addr as usize]
                        && let Some(&(expected_pc, ref target)) = self.iat_builtins.get(&iat_addr)
                    {
                        let idx = match target {
                            super::IatBuiltin::Layout(idx) => {
                                use_layout_iat = true;
                                *idx
                            }
                            super::IatBuiltin::Local(fn_name) => {
                                *iat_index.entry(fn_name.clone()).or_insert_with(|| {
                                    let n = iat_fns.len() as u32;
                                    iat_fns.push(fn_name.clone());
                                    n
                                })
                            }
                        };
                        plan.iat_calls.insert(c.exit.at, (expected_pc, idx));
                    }
                }
            }
        }
        let checked = plan.targets();
        let kept = self.kept.as_ref();
        let wasm_kept = self.wasm_kept.as_ref().or(kept);
        plan.kept = kept.map(|k| {
            let list = |f: &Func| (f.entry, k.list(f.entry).iter().copied().collect());
            part.funcs.iter().map(list).collect()
        });
        plan.kept_wasm = self.wasm_kept.as_ref().map(|k| {
            let list = |f: &Func| (f.entry, k.list(f.entry).iter().copied().collect());
            part.funcs.iter().map(list).collect()
        });
        if let Some(marks) = self.returns_flags.take() {
            plan.return_flags(marks.returned);
            plan.read_flags(marks.read);
            plan.pointer_flags(
                marks.pointer_flag_calls,
                marks.pointer_flag_resumes,
                marks.pointer_returned,
            );
            plan.words = Some(marks.words);
            plan.frames = Some(marks.frames);
            plan.direction = marks.direction;
            // H351: preserve single-region `direct_ret_pop` entries computed by `Indirect::new`
            // alongside `marks.bodies.ret_pop` instead of overwriting the map.
            merge_bodies(&mut plan.bodies, marks.bodies);
            if let Some(kept) = kept {
                for entries in plan.bodies.owners.values_mut() {
                    entries.retain(|pc, _| kept.keeps(*pc));
                }
            }
        }
        if plan.registers.is_some() && target != Some(super::Target::Wasm) {
            let cuts = llvm::compute_cycle_cuts(&ir.regions, (!hints.is_empty()).then_some(&hints));
            let normal_ret = plan
                .bodies
                .normal_ret
                .clone()
                .unwrap_or_else(|| llvm::prove_normal_returns(ir.regions.iter()));
            let closed = llvm::prove_closed_callees(
                ir.regions.iter(),
                &normal_ret,
                &cuts,
                (!hints.is_empty()).then_some(&hints),
                &crate::calls::X86_64,
                &available,
            );
            let no_ret_addr = llvm::prove_unread_ret_addr(ir.regions.iter(), &closed);
            plan.bodies.poll_entries = Some(cuts);
            plan.bodies.closed = Some(closed);
            plan.bodies.no_ret_addr = Some(no_ret_addr);
        }
        // A constant pc handed out that is no entry: a gap in kept.rs's rules, found here and
        // not when a player gets there.
        let gaps = std::cell::RefCell::new(std::collections::BTreeSet::new());
        let need_for = |k: Option<&super::kept::Kept>, pc: u32| {
            if let Some(Err(e)) = k.map(|k| k.need(part, pc)) {
                gaps.borrow_mut().insert(e);
            }
        };
        let need = |pc: u32| need_for(kept, pc);
        if let Some(k) = kept {
            for r in &ir.regions {
                let cases = r.entries.iter().map(|e| e.0).collect();
                if let Err(e) = k.need_all(r.pc, &cases) {
                    gaps.borrow_mut().insert(e);
                }
            }
        }
        if let Some(k) = self.wasm_kept.as_ref() {
            for r in &ir.regions {
                let cases = r.entries.iter().map(|e| e.0).collect();
                if let Err(e) = k.need_all(r.pc, &cases) {
                    gaps.borrow_mut().insert(e);
                }
            }
        }
        let called = std::cell::RefCell::new(std::collections::BTreeSet::new());
        let resolve = |t: u32| -> Option<String> {
            let &o = part.owner.get(&t)?;
            need(t);
            called.borrow_mut().insert(o);
            Some(format!("tcc_{o:x}"))
        };
        // One module per function, named by its entry: build.rs caches each object under a hash
        // of its module, so a translator change that touches a few functions recompiles only those.
        // On native register-form modules (x86-64 and ARM64), hold the first `.ll-x86_64` and
        // `.ll-aarch64` to append the shared `@tcir_enter` adapter and compact 4-byte offset table
        // `@{table_sym}`.
        let mut names = HashSet::new();
        let mut has_mid: HashSet<u32> = HashSet::new();
        let mut first_x64: Option<(u32, String, String)> = None;
        let mut first_arm64: Option<(u32, String, String)> = None;
        for (name, emitted) in modules_for_emitted(&ir.regions, &resolve, plan, target) {
            let ll = emitted.ll;
            let target_kept = target_kept_for(&name, kept, wasm_kept);
            emitted
                .handed
                .into_iter()
                .for_each(|pc| need_for(target_kept, pc));
            if let Some(stem) = name.strip_suffix(".ll-x86_64")
                && let Some(hex) = stem.strip_prefix("t_")
                && let Ok(pc) = u32::from_str_radix(hex, 16)
            {
                let mid_pat = format!("@tm_{pc:x}(");
                if ll
                    .lines()
                    .any(|l| l.starts_with("define ") && l.contains(&mid_pat))
                {
                    has_mid.insert(pc);
                }
                if !dos && first_x64.is_none() {
                    names.insert(name.clone());
                    first_x64 = Some((pc, name, ll));
                    continue;
                }
            } else if let Some(stem) = name.strip_suffix(".ll-aarch64")
                && let Some(hex) = stem.strip_prefix("t_")
                && let Ok(pc) = u32::from_str_radix(hex, 16)
                && !dos
                && first_arm64.is_none()
            {
                names.insert(name.clone());
                first_arm64 = Some((pc, name, ll));
                continue;
            }
            write_if_changed(&format!("{dir}/{name}"), ll.as_bytes())?;
            names.insert(name);
        }
        let mut ir_funcs_native = None;
        if let Some((first_pc, first_name, mut first_ll)) = first_x64 {
            use crate::tables::CodeRow;
            use runtime::codemap::{IR_FLAGS_CLEAR, IR_FLAGS_CLEAR_DF, IR_FLAGS_KEEP};
            let table_sym = format!("tcir_bodies_{first_pc:x}");
            let mut ir_rows = Vec::with_capacity(part.owner.len());
            for (&addr, &owner) in &part.owner {
                let row = if self.ir_lowered.contains(&owner) {
                    if !self.is_entry(addr) {
                        CodeRow::Rust("runtime::interp_api::dropped".to_string())
                    } else if addr == owner {
                        let whole = part.split.get(&owner).copied().unwrap_or(owner);
                        let reads = (self.ir_call_flags.as_ref())
                            .is_some_and(|(entry, _)| entry.contains(&whole));
                        let split = part.split.contains_key(&owner);
                        let flags = if owner != whole {
                            IR_FLAGS_KEEP
                        } else if reads || split {
                            IR_FLAGS_CLEAR_DF
                        } else {
                            IR_FLAGS_CLEAR
                        };
                        CodeRow::Ir {
                            body: format!("tr_{owner:x}"),
                            flags,
                        }
                    } else if has_mid.contains(&owner) {
                        CodeRow::Ir {
                            body: format!("tm_{owner:x}"),
                            flags: IR_FLAGS_KEEP,
                        }
                    } else {
                        CodeRow::Rust("runtime::interp_api::dropped".to_string())
                    }
                } else if self.ir_refused.contains(&owner) {
                    CodeRow::Rust("runtime::interp_api::refused".to_string())
                } else {
                    CodeRow::Rust(Self::func_name(owner))
                };
                ir_rows.push((addr, row));
            }
            let (expr, bodies) =
                crate::tables::code_map_ir(&ir_rows, &table_sym, self.code_map_range())?;
            let iat_table_sym = if use_layout_iat {
                Some("tcir_iat_layout".to_string())
            } else {
                (!iat_fns.is_empty()).then(|| format!("tcir_iat_{first_pc:x}"))
            };
            if !bodies.is_empty() {
                first_ll = llvm::tcir_enter_table(
                    &crate::calls::X86_64,
                    &table_sym,
                    &bodies,
                    iat_table_sym.as_deref(),
                    &first_ll,
                    folded,
                );
                if let Some((_, ref arm_name, mut arm_ll)) = first_arm64.take() {
                    arm_ll = llvm::tcir_enter_table(
                        &crate::calls::ARM64,
                        &table_sym,
                        &bodies,
                        iat_table_sym.as_deref(),
                        &arm_ll,
                        folded,
                    );
                    write_if_changed(&format!("{dir}/{arm_name}"), arm_ll.as_bytes())?;
                }
                ir_funcs_native = Some(expr);
                if !use_layout_iat && let Some(sym) = &iat_table_sym {
                    self.line(format!(
                        "#[cfg(all(any(target_arch = \"x86_64\", target_arch = \"aarch64\"), not(tcir_checked_depth)))]\n#[unsafe(no_mangle)]\n#[allow(non_upper_case_globals)]\npub static {sym}: [ContFn; {}] = [{}];",
                        iat_fns.len(),
                        iat_fns.join(", ")
                    ));
                }
            }
            write_if_changed(&format!("{dir}/{first_name}"), first_ll.as_bytes())?;
        }
        if let Some((_, arm_name, arm_ll)) = first_arm64 {
            write_if_changed(&format!("{dir}/{arm_name}"), arm_ll.as_bytes())?;
        }
        self.ir_funcs_native = ir_funcs_native;
        let gaps = gaps.into_inner();
        if !gaps.is_empty() {
            let list: Vec<String> = gaps.into_iter().collect();
            anyhow::bail!("{}", list.join("\n"));
        }
        // Stale modules: functions no longer lowered, and the per-part era's part_NNN.ll.
        if let Ok(rd) = std::fs::read_dir(&dir) {
            for e in rd.flatten() {
                let n = e.file_name().to_string_lossy().to_string();
                if (n.ends_with(".ll")
                    || n.ends_with(".ll-x86_64")
                    || n.ends_with(".ll-aarch64")
                    || n.ends_with(".ll-wasm32"))
                    && !names.contains(&n)
                {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
        log::info!("{}", wrote(&names));
        // A compile error with a runtime whose features IR functions would ignore, or whose IR
        // calling convention (exit kinds, Context layout) isn't the one this tc compiled for.
        self.line(ir_mode_check_line(dos, vga_planar, folded, ir_has_tso));
        // Another target's text runs in a browser too, only slower, so nothing else would tell.
        // Text for wasm in a native build is slower at most as well: that builds.
        if target != Some(super::Target::Wasm) {
            self.line(NOT_FOR_WASM);
        }
        let has_native_ir = self.ir_funcs_native.is_some();
        let non_native = if !has_native_ir {
            ""
        } else {
            "#[cfg(any(not(any(target_arch = \"x86_64\", target_arch = \"aarch64\")), tcir_checked_depth))]\n"
        };
        for pc in checked {
            let name = Self::func_name(pc);
            self.line(format!(
                "{non_native}#[unsafe(no_mangle)] pub extern \"C\" fn tcic_{pc:x}(st: *mut u8) -> u32 {{ \
                 unsafe {{ runtime::tcir::cached_leaf(st, {pc:#x}, {name}) }} }}"
            ));
        }
        // Share the check across sites with the same predictions. Calling
        // the registered wrapper keeps depth, redirects and unwind behavior
        // identical to a dispatch cache hit, including for non-leaves.
        for (pcs, symbol) in profiled {
            let mut body = String::new();
            for pc in pcs {
                let name = Self::func_name(pc);
                let _ = writeln!(
                    body,
                    "if target == {pc:#x} && runtime::tcir::cached_leaf(st, {pc:#x}, {name}) != 0 {{ \
                     return runtime::tcir::shim(st, {pc:#x}, {name}); }}"
                );
            }
            self.line(format!(
                "{non_native}#[unsafe(no_mangle)] pub extern \"C-unwind\" fn {symbol}(st: *mut u8, target: u32) -> u32 {{ \
                 unsafe {{ {body} runtime::tcir::tcir_dispatch(st, target) }} }}"
            ));
        }
        for o in called.into_inner() {
            let name = Self::func_name(o);
            let cfg = if has_native_ir && self.ir_lowered.contains(&o) {
                "#[cfg(any(not(any(target_arch = \"x86_64\", target_arch = \"aarch64\")), tcir_checked_depth))]\n"
            } else {
                ""
            };
            self.line(format!(
                "{cfg}#[unsafe(no_mangle)] pub extern \"C-unwind\" fn tcc_{o:x}(st: *mut u8, entry: u32) -> u32 {{ \
                 unsafe {{ runtime::tcir::shim(st, entry, {name}) }} }}"
            ));
        }
        let loops = format!("{dir}/loops.txt");
        if ir.loops.is_empty() {
            let _ = std::fs::remove_file(loops);
        } else {
            write_if_changed(&loops, ir.loops.as_bytes())?;
        }
        let mut mn: BTreeMap<String, usize> = BTreeMap::new();
        // Functions only one refused mnemonic keeps out (what lowering it would gain).
        let mut sole: BTreeMap<&str, usize> = BTreeMap::new();
        for (e, w, at) in &ir.unlowered {
            if let Some([one]) = ir.blockers.get(e).map(|b| &b[..]) {
                *sole.entry(one).or_default() += 1;
            }
            if let Some((_, m)) = at {
                *mn.entry(format!("{w} {m:?}")).or_default() += 1;
            }
        }
        let steps = format!("{dir}/steps.txt");
        if !ir.steps.is_empty() {
            let count =
                |f: fn(&super::tcir_steps::Site) -> bool| ir.steps.iter().filter(|s| f(s)).count();
            log::info!(
                "tc IR: {} instructions left to an interpreter step ({} in loops, {} SSE ones \
                 without --sse, {} of extensions cpuid doesn't report, {} that stop the program if \
                 they run): {steps}",
                ir.steps.len(),
                count(|s| s.in_loop),
                count(|s| s.kind == super::tcir_steps::Kind::NoSse),
                count(|s| s.kind == super::tcir_steps::Kind::NoCpu),
                count(|s| s.kind == super::tcir_steps::Kind::Stops)
            );
            if let Some(w) = super::tcir_steps::stops_warning(&ir.steps) {
                log::warn!("{w}");
            }
        }
        let mut top: Vec<(usize, String)> = mn.into_iter().map(|(k, v)| (v, k)).collect();
        top.sort_unstable_by(|a, b| b.cmp(a));
        log::info!("{}; top: {:?}", ir.summary(), &top[..top.len().min(12)]);
        // The columns: inline, through Rust mode's runtime helpers (of those, the functions
        // with a divide error delivered in place, Context::divide_error, and with a trap, the
        // interpreter step's report in place, tcir_trap), with an interpreter
        // step where Rust mode has a translation gap (a function counts in the last that
        // applies).
        let (mut helper, mut divide, mut trap, mut step) = (0, 0, 0, 0);
        for r in &ir.regions {
            let h = r.helper_ops();
            if h.steps > 0 {
                step += 1;
            } else if h.helpers > 0 {
                helper += 1;
                divide += (h.divide > 0) as usize;
                trap += (h.traps > 0) as usize;
            }
        }
        log::info!(
            "tc IR: columns: lowered {} (inline {}, helper-call {} (divide-error {}, trap {}), step {}), not lowered {}",
            ir.lowered.len(),
            ir.lowered.len() - helper - step,
            helper,
            divide,
            trap,
            step,
            ir.unlowered.len()
        );
        // The guards on their own line: a lowered function may still run rewritten code in the
        // interpreter (runtime ircount's `guard` line counts how often).
        let guards: Vec<(u32, u32)> = ir
            .regions
            .iter()
            .flat_map(|r| guard_addrs(r).into_iter().map(|a| (r.pc, a)))
            .collect();
        log::info!(
            "tc IR: self-modified code guards: {} in {} functions (function/address): {}",
            guards.len(),
            guards.iter().map(|g| g.0).collect::<HashSet<u32>>().len(),
            guards
                .iter()
                .take(40)
                .map(|(f, a)| format!("{f:x}/{a:x}"))
                .collect::<Vec<_>>()
                .join(" ")
        );
        let mut sole: Vec<(usize, &str)> = sole.into_iter().map(|(k, v)| (v, k)).collect();
        sole.sort_unstable_by(|a, b| b.cmp(a));
        log::info!(
            "tc IR: sole blockers (functions one mnemonic keeps out): {:?}",
            &sole[..sole.len().min(20)]
        );
        write_if_changed(&format!("{outdir}/build.rs"), BUILD_RS.as_bytes())?;
        Ok(())
    }
}

/// `TC_TSO` mode (`auto`, `on`, or `off`): controls software TSO memory ordering in emitted
/// LLVM IR (`.ll-aarch64`, `.ll-wasm32`, generic `.ll`). Defaults to `auto` (off on all targets
/// while Web is single-threaded and ARM64 takes turns by default; enable explicitly with
/// `TC_TSO=on`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum TsoSetting {
    Auto,
    On,
    Off,
}

pub(super) fn parse_tso(var: Option<&str>) -> TsoSetting {
    match var.map(str::trim) {
        None | Some("") | Some("auto") => TsoSetting::Auto,
        Some("on") | Some("1") => TsoSetting::On,
        Some("off") | Some("0") => TsoSetting::Off,
        Some(v) => panic!("TC_TSO={v}: expected auto, on or off"),
    }
}

/// Native register-form modules (`.ll-x86_64`, `.ll-aarch64`) emit from the native `kept` list;
/// depth-checked targets (`.ll-wasm32` and portable `.ll`) emit from `wasm_kept`.
pub(super) fn target_kept_for<'a>(
    name: &str,
    kept: Option<&'a super::kept::Kept>,
    wasm_kept: Option<&'a super::kept::Kept>,
) -> Option<&'a super::kept::Kept> {
    if name.ends_with(".ll-x86_64") || name.ends_with(".ll-aarch64") {
        kept
    } else {
        wasm_kept
    }
}

/// `<crate>/ir/t_<entry>.ll` for each lowered function: a module of its own, so its text (the
/// cache key's input) depends only on that function and the callees it names.
/// Lazy: a big game's modules are GBs of text.
#[cfg(test)]
pub(crate) fn modules<'a>(
    regions: &'a [ir::Region],
    resolve: &'a dyn Fn(u32) -> Option<String>,
    plan: llvm::Indirect<'a>,
) -> impl Iterator<Item = (String, String)> + 'a {
    modules_for(regions, resolve, plan, None)
}

/// Like `modules`, emitting only the per-architecture variants needed for `target`:
/// - `Some(Target::Native)`: `.ll`, `.ll-x86_64`, and `.ll-aarch64` (no `.ll-wasm32`).
/// - `Some(Target::Wasm)`: `.ll` and `.ll-wasm32` (no `.ll-x86_64` or `.ll-aarch64`).
/// - `None` (portable): all variants.
pub(crate) fn modules_for<'a>(
    regions: &'a [ir::Region],
    resolve: &'a dyn Fn(u32) -> Option<String>,
    plan: llvm::Indirect<'a>,
    target: Option<super::Target>,
) -> impl Iterator<Item = (String, String)> + 'a {
    let tso_setting = parse_tso(std::env::var("TC_TSO").ok().as_deref());
    modules_for_tso(regions, resolve, plan, target, tso_setting)
}

pub(super) fn modules_for_tso<'a>(
    regions: &'a [ir::Region],
    resolve: &'a dyn Fn(u32) -> Option<String>,
    plan: llvm::Indirect<'a>,
    target: Option<super::Target>,
    tso_setting: TsoSetting,
) -> impl Iterator<Item = (String, String)> + 'a {
    modules_for_tso_emitted(regions, resolve, plan, target, tso_setting)
        .map(|(name, e)| (name, e.ll))
}

pub(crate) fn modules_for_emitted<'a>(
    regions: &'a [ir::Region],
    resolve: &'a dyn Fn(u32) -> Option<String>,
    plan: llvm::Indirect<'a>,
    target: Option<super::Target>,
) -> impl Iterator<Item = (String, llvm::Emitted)> + 'a {
    let tso_setting = parse_tso(std::env::var("TC_TSO").ok().as_deref());
    modules_for_tso_emitted(regions, resolve, plan, target, tso_setting)
}

pub(super) fn modules_for_tso_emitted<'a>(
    regions: &'a [ir::Region],
    resolve: &'a dyn Fn(u32) -> Option<String>,
    mut plan: llvm::Indirect<'a>,
    target: Option<super::Target>,
    tso_setting: TsoSetting,
) -> impl Iterator<Item = (String, llvm::Emitted)> + 'a {
    let non_x86_tso = match tso_setting {
        TsoSetting::On => true,
        TsoSetting::Off => false,
        TsoSetting::Auto => plan.tso,
    };
    // H56: Wasm never runs parallel threads by default, so `.ll-wasm32` (and `Target::Wasm`
    // portable `.ll`) only emit software TSO ordering when `TC_TSO=on`.
    let wasm_tso = matches!(tso_setting, TsoSetting::On);
    let x86_tso = matches!(tso_setting, TsoSetting::On);
    let by_pc = regions.iter().map(|r| (r.pc, r)).collect();
    let emit_native = target != Some(super::Target::Wasm);
    let emit_wasm = target != Some(super::Target::Native);
    if !emit_native {
        plan.wasm = true;
    }
    regions.iter().flat_map(move |r| {
        let _at = At("writing", r.pc);
        let portable_tso = if emit_native { non_x86_tso } else { wasm_tso };
        let (ll, native) = if let Some(row) = plan.registers {
            plan.tso = portable_tso && !r.dos;
            let ll = llvm::module_tc_portable_emitted(r, &by_pc, resolve, &plan);
            plan.tso = x86_tso && !r.dos;
            let native = (emit_native && !r.dos)
                .then(|| llvm::module_tc_body_emitted(r, &by_pc, resolve, &plan, row));
            (ll, native)
        } else {
            plan.tso = portable_tso && !r.dos;
            llvm::module_tc_linked_emitted(r, &by_pc, resolve, &plan)
        };
        let native = native.map(|e| (format!("t_{:x}.ll-x86_64", r.pc), e));
        plan.tso = non_x86_tso && !r.dos;
        let arm64 = (emit_native && plan.registers.is_some() && !r.dos).then(|| {
            let body =
                llvm::module_tc_body_emitted(r, &by_pc, resolve, &plan, &crate::calls::ARM64);
            (format!("t_{:x}.ll-aarch64", r.pc), body)
        });
        plan.tso = wasm_tso && !r.dos;
        let wasm = (emit_wasm && plan.registers.is_some() && !r.dos).then(|| {
            let body =
                llvm::module_tc_body_emitted(r, &by_pc, resolve, &plan, &crate::calls::WASM32);
            (format!("t_{:x}.ll-wasm32", r.pc), body)
        });
        std::iter::once((format!("t_{:x}.ll", r.pc), ll))
            .chain(native)
            .chain(arm64)
            .chain(wasm)
    })
}

/// The log's line for the files in `ir/`, by the target a file is for (`.ll`: every other one).
/// tools/verify_ir.py (deusex-web) compares the total with the files it checked.
pub(super) fn wrote(names: &HashSet<String>) -> String {
    let of = |kind| names.iter().filter(|n| n.ends_with(kind)).count();
    let (native, arm64, wasm) = (of(".ll-x86_64"), of(".ll-aarch64"), of(".ll-wasm32"));
    format!(
        "tc IR: wrote {} IR files ({} .ll, {native} .ll-x86_64, {arm64} .ll-aarch64, {wasm} .ll-wasm32)",
        names.len(),
        names.len() - native - arm64 - wasm
    )
}

/// The generated crate's build.rs in IR mode (tcir_build.rs, written verbatim).
pub(super) const BUILD_RS: &str = include_str!("tcir_build.rs");

/// Replace `plan` with `marks`, keeping any single-region `ret_pop` entries computed by
/// `Indirect::new` that `marks` did not already supply (H351).
pub(super) fn merge_bodies(plan: &mut llvm::BodyFacts, marks: llvm::BodyFacts) {
    let prev_ret_pop = std::mem::take(&mut plan.ret_pop);
    *plan = marks;
    for (pc, n) in prev_ret_pop {
        plan.ret_pop.entry(pc).or_insert(n);
    }
}

/// Removes what an earlier IR-mode run left in `outdir` (its `ir/` and the build.rs tc wrote),
/// so a run with nothing lowered, or a Rust-mode run, doesn't link stale IR objects.
pub(super) fn clear_ir(outdir: &str) {
    let _ = std::fs::remove_dir_all(format!("{outdir}/ir"));
    let b = format!("{outdir}/build.rs");
    if std::fs::read_to_string(&b).is_ok_and(|t| t.starts_with(BUILD_RS_MARK)) {
        let _ = std::fs::remove_file(b);
    }
}

/// How the build.rs tc writes starts (clear_ir removes only that one).
const BUILD_RS_MARK: &str = "// Written by tc (IR mode)";

#[cfg(test)]
mod tests {
    /// R8 / X1 compatibility env check: unset, empty, and `TC_IR=all` succeed; any other `TC_IR`
    /// value, any retired Rust-mode env var, non-empty `TC_KEEP_FUNCS`, or malformed `TC_HOOK`
    /// returns a clear error.
    #[test]
    fn check_ir_env_accepts_all_and_rejects_rust_mode_vars() {
        let with = |vars: &[(&str, &str)]| {
            super::check_ir_env_with(|k| {
                let v = vars.iter().find(|(n, _)| *n == k)?;
                Some(v.1.to_string())
            })
        };
        assert!(with(&[]).is_ok());
        assert!(with(&[("TC_IR", "")]).is_ok());
        assert!(with(&[("TC_IR", "all")]).is_ok());
        assert!(with(&[("TC_IR", "all"), ("TC_KEEP_FUNCS", ""), ("TC_HOOK", "")]).is_ok());
        assert!(with(&[("TC_HOOK", "0x1000,401020")]).is_ok());
        let err = with(&[("TC_IR", "0")]).unwrap_err().to_string();
        assert!(
            err.contains("TC_IR=0") && err.contains("Rust mode has been removed"),
            "{err}"
        );
        let err = with(&[("TC_IR", "funcs.txt")]).unwrap_err().to_string();
        assert!(
            err.contains("TC_IR=funcs.txt") && err.contains("Rust mode has been removed"),
            "{err}"
        );
        for &name in super::RETIRED_RUST_ENV {
            assert!(with(&[(name, "")]).is_ok(), "{name} empty must succeed");
            for val in ["1", "0", "check"] {
                let err = with(&[(name, val)]).unwrap_err().to_string();
                assert!(
                    err.contains(name) && err.contains("Rust mode has been removed"),
                    "{name}={val}: {err}"
                );
            }
        }
        let err = with(&[("TC_KEEP_FUNCS", "keep.txt")])
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("TC_KEEP_FUNCS") && err.contains("not in IR mode yet, ticket 3395"),
            "{err}"
        );
        for bad in [
            "nothex",
            "0x1000,",
            ",0x1000",
            "0x1000,,0x2000",
            "0x100000000",
        ] {
            let err = with(&[("TC_HOOK", bad)]).unwrap_err().to_string();
            assert!(err.contains("TC_HOOK"), "TC_HOOK={bad:?}: {err}");
        }
    }

    /// The flat address form is for images that leave both edges of the address space
    /// unmapped, load_pe's null page aside. Anything else (an image based low, as a DOS
    /// program's memory is; a mapping reaching the last 64 KiB) keeps the wrapping form,
    /// whatever TC_IR_ADDR asks for.
    #[test]
    fn flat_addresses_need_clear_edges() {
        use super::flat_addresses;
        use crate::llvm::Addresses::{Checked, Flat, Wrapping};
        let module = |bits, flat_dos| {
            crate::Module::Windows(crate::WindowsModule {
                bits,
                flat_dos,
                ..Default::default()
            })
        };
        let windows = module(32, false);
        let m = |addr: u32, size: u32, section: bool| runtime::Mapping {
            desc: String::new(),
            addr,
            size,
            section,
        };
        let image = vec![
            m(0, 0x1000, false),
            m(0x1_0000, 0x10_0000, false),
            m(0x40_0000, 0x8_0000, true),
        ];
        assert_eq!(flat_addresses(&windows, &image, None), Flat);
        assert_eq!(flat_addresses(&windows, &image, Some("check")), Checked);
        assert_eq!(flat_addresses(&windows, &image, Some("wrap")), Wrapping);
        assert_eq!(flat_addresses(&windows, &[], None), Flat);
        // A DOS, flat DOS or 64-bit module keeps the wrapping form wherever it is mapped.
        for var in [None, Some("check"), Some("wrap")] {
            for other in [
                module(32, true),
                module(64, false),
                crate::Module::DOS(Default::default()),
            ] {
                assert_eq!(flat_addresses(&other, &image, var), Wrapping);
                assert_eq!(flat_addresses(&other, &[], var), Wrapping);
            }
        }
        let with = |extra: runtime::Mapping| {
            let mut v = image.clone();
            v.push(extra);
            let form = flat_addresses(&windows, &v, None);
            // =check never asks for more than the default does.
            let checked = flat_addresses(&windows, &v, Some("check"));
            assert_eq!(checked == Checked, form == Flat);
            assert_eq!(flat_addresses(&windows, &v, Some("wrap")), Wrapping);
            form
        };
        // Up to the last 64 KiB, and no further.
        assert_eq!(with(m(0xfffe_0000, 0x1_0000, false)), Flat);
        assert_eq!(with(m(0xfffe_0000, 0x1_0001, false)), Wrapping);
        assert_eq!(with(m(0xffff_0000, 0x1000, true)), Wrapping);
        assert_eq!(with(m(0xffff_f000, 0x1000, false)), Wrapping);
        // From 64 KiB, and no lower: only the null page's own reservation.
        assert_eq!(with(m(0x1_0000, 0x1000, true)), Flat);
        assert_eq!(with(m(0xffff, 0x1000, false)), Wrapping);
        assert_eq!(with(m(0x1000, 0x1000, false)), Wrapping);
        assert_eq!(with(m(0x1000, 0x9_f000, true)), Wrapping);
        assert_eq!(
            flat_addresses(&windows, &[m(0, 0x1_0000, false)], None),
            Flat
        );
        assert_eq!(
            flat_addresses(&windows, &[m(0, 0x1_0001, false)], None),
            Wrapping
        );
        // An image's own section at zero is memory the program uses.
        assert_eq!(
            flat_addresses(&windows, &[m(0, 0x1000, true)], None),
            Wrapping
        );
    }

    #[test]
    #[should_panic(expected = "TC_IR_ADDR=flat: expected wrap or check")]
    fn flat_addresses_reject_other_settings() {
        let module = crate::Module::Windows(Default::default());
        super::flat_addresses(&module, &[], Some("flat"));
    }

    /// Each blocker alone keeps the module in Rust mode; TC_FOLD_LOW too (issue 2425). A flat
    /// DOS module is none of them (issue 2852; tests_tcir_dos.rs).
    #[test]
    fn ir_blockers() {
        use super::{IrBlockers, ir_allowed};
        assert!(ir_allowed(IrBlockers::default()));
        assert_eq!(super::kept_out(IrBlockers::default()), None);
        let each: [fn(&mut IrBlockers); 4] = [
            |b| b.long = true,
            |b| b.call_profile = true,
            |b| b.trace = true,
            |b| b.fold_low = true,
        ];
        for (k, set) in each.iter().enumerate() {
            let mut b = IrBlockers::default();
            set(&mut b);
            assert!(!ir_allowed(b), "blocker {k}");
            assert_eq!(super::kept_out(b).is_some(), k > 0, "blocker {k}");
        }
    }

    #[test]
    fn ir_mode_check_encodes_fold_and_tso() {
        let abi = runtime::exit_kind::ABI;
        assert_eq!(
            super::ir_mode_check_line(false, false, false, false),
            format!("runtime::ir_mode_check!({abi});")
        );
        assert_eq!(
            super::ir_mode_check_line(false, false, false, true),
            format!("runtime::ir_mode_check!(tso {abi});")
        );
        assert_eq!(
            super::ir_mode_check_line(false, false, true, false),
            format!("runtime::ir_mode_check!(fold {abi});")
        );
        assert_eq!(
            super::ir_mode_check_line(false, false, true, true),
            format!("runtime::ir_mode_check!(fold tso {abi});")
        );
        assert_eq!(
            super::ir_mode_check_line(true, false, false, false),
            format!("runtime::ir_mode_check!(dos {abi});")
        );
        assert_eq!(
            super::ir_mode_check_line(true, true, false, false),
            format!("runtime::ir_mode_check!(dos planar {abi});")
        );
    }

    /// F3: a Rust-mode run (or one with nothing lowered) removes an earlier IR run's `ir/` and
    /// tc's build.rs, and keeps a build.rs tc didn't write.
    #[test]
    fn clear_ir_removes_stale_ir_only() {
        let d = std::env::temp_dir().join(format!("tc-clear-ir-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("ir")).unwrap();
        std::fs::write(d.join("ir/part_000.ll"), "define").unwrap();
        std::fs::write(d.join("build.rs"), super::BUILD_RS).unwrap();
        let out = d.to_str().unwrap();
        super::clear_ir(out);
        assert!(!d.join("ir").exists());
        assert!(!d.join("build.rs").exists());
        std::fs::write(d.join("build.rs"), "fn main() {}\n").unwrap();
        super::clear_ir(out);
        assert!(d.join("build.rs").exists(), "not tc's: kept");
        assert!(super::BUILD_RS.starts_with(super::BUILD_RS_MARK));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn readonly_ranges_excludes_writable_iat_smc_dll_and_virtual_protect() {
        use super::readonly_ranges;
        let map = |addr: u32, size: u32, section: bool| runtime::Mapping {
            desc: String::new(),
            addr,
            size,
            section,
        };
        let imp = |func: &str, iat_addr: u32| crate::Import {
            dll: "kernel32.dll".into(),
            func: func.into(),
            iat_addr,
            addr: 0,
            data: false,
            module: false,
        };
        let mappings = vec![
            map(0, 0x1000, false),
            map(0x40_0000, 0x1000, false), // headers
            map(0x40_1000, 0x2000, true),  // .text (RO)
            map(0x40_3000, 0x1000, true),  // .rdata (RO, contains IAT at 0x403100)
            map(0x40_4000, 0x1000, true),  // .data (writable)
        ];
        let base_mod = || crate::WindowsModule {
            image_base: 0x40_0000,
            image_size: 0x5000,
            headers: 0x40_0000..0x40_1000,
            writable: std::iter::once(0x40_4000..0x40_5000).collect(),
            imports: vec![imp("ExitProcess", 0x40_3100)],
            bits: 32,
            ..Default::default()
        };
        // Clean 32-bit EXE: .text + .rdata minus the 4-byte IAT slot at 0x403100.
        let ro = readonly_ranges(&crate::Module::Windows(base_mod()), &mappings, false, None);
        assert_eq!(ro, vec![0x40_1000..0x40_3100, 0x40_3104..0x40_4000]);

        // SMC, DLL, flat DOS, 64-bit, or VirtualProtect/GetProcAddress imports all disable it.
        assert!(
            readonly_ranges(&crate::Module::Windows(base_mod()), &mappings, true, None).is_empty()
        );
        let mut dll = base_mod();
        dll.is_dll = true;
        assert!(readonly_ranges(&crate::Module::Windows(dll), &mappings, false, None).is_empty());
        let mut fdos = base_mod();
        fdos.flat_dos = true;
        assert!(readonly_ranges(&crate::Module::Windows(fdos), &mappings, false, None).is_empty());
        let mut m64 = base_mod();
        m64.bits = 64;
        assert!(readonly_ranges(&crate::Module::Windows(m64), &mappings, false, None).is_empty());
        for api in ["VirtualProtect", "GetProcAddress", "LoadLibraryA"] {
            let mut m = base_mod();
            m.imports.push(imp(api, 0x40_3104));
            assert!(
                readonly_ranges(&crate::Module::Windows(m), &mappings, false, None).is_empty(),
                "{api} must disable readonly_ranges"
            );
        }
    }

    /// H56/H57: default `TC_TSO=auto` emits zero software TSO ordering (`@tcir_parallel`,
    /// `_st`/`_tso` splits, `load atomic`/`store atomic`) for `.ll-wasm32`, `.ll-aarch64`, and
    /// `.ll`. Only explicit `TC_TSO=on` turns it on.
    #[test]
    fn default_auto_omits_tso_for_wasm32_and_aarch64_until_tso_on() {
        use std::collections::BTreeMap;

        // mov eax, [0x4000]; mov [0x4004], eax; ret
        let code: &[u8] = &[
            0xa1, 0x00, 0x40, 0x00, 0x00, 0xa3, 0x04, 0x40, 0x00, 0x00, 0xc3,
        ];
        let mut dec = iced_x86::Decoder::with_ip(32, code, 0x1000, 0);
        let insns: Vec<iced_x86::Instruction> = dec.iter().collect();
        let f = crate::front::tcfn::form(0x1000, &[(0x1000, &insns[..])])
            .expect("formed")
            .with_atomics(true);
        let (r, st) = crate::front::tcfn::lower(&f);
        assert_eq!(st.fallbacks, 0);
        let regions = [r];
        let resolve = |pc| Some(format!("tcc_{pc:x}"));

        let make_plan = || {
            let mut plan = crate::llvm::Indirect::new(&regions, &[], |_| true);
            plan.registers = Some(&crate::calls::X86_64);
            plan
        };

        // Default plan (`plan.tso = false`) with `TsoSetting::Auto`: zero TSO on every variant.
        let plan = make_plan();
        assert!(!plan.tso);
        let auto_out: BTreeMap<String, String> =
            super::modules_for_tso(&regions, &resolve, plan, None, super::TsoSetting::Auto)
                .collect();
        for ext in [".ll", ".ll-x86_64", ".ll-aarch64", ".ll-wasm32"] {
            let ll = &auto_out[&format!("t_1000{ext}")];
            assert!(
                !ll.contains("@tcir_parallel"),
                "default {ext} must not reference @tcir_parallel:\n{ll}"
            );
            assert!(
                !ll.contains("_tso(") && !ll.contains("_st("),
                "default {ext} must not emit _st/_tso split thunks:\n{ll}"
            );
            assert!(
                !ll.contains("load atomic ") && !ll.contains("store atomic "),
                "default {ext} must not emit atomic guest memory ops:\n{ll}"
            );
        }

        // Even if a caller sets `plan.tso = true`, `TsoSetting::Auto` still omits TSO for
        // `Target::Wasm` and `.ll-wasm32` (H56).
        let mut forced_plan = make_plan();
        forced_plan.tso = true;
        let wasm_auto: BTreeMap<String, String> = super::modules_for_tso(
            &regions,
            &resolve,
            forced_plan,
            Some(crate::codegen::Target::Wasm),
            super::TsoSetting::Auto,
        )
        .collect();
        for ext in [".ll", ".ll-wasm32"] {
            let ll = &wasm_auto[&format!("t_1000{ext}")];
            assert!(
                !ll.contains("@tcir_parallel")
                    && !ll.contains("_tso(")
                    && !ll.contains("_st(")
                    && !ll.contains("load atomic ")
                    && !ll.contains("store atomic "),
                "Target::Wasm under Auto must omit TSO in {ext}:\n{ll}"
            );
        }

        // Explicit `TC_TSO=on`: both `.ll-aarch64` and `.ll-wasm32` emit software TSO.
        let on_out: BTreeMap<String, String> =
            super::modules_for_tso(&regions, &resolve, make_plan(), None, super::TsoSetting::On)
                .collect();
        let arm_on = &on_out["t_1000.ll-aarch64"];
        assert!(
            arm_on.contains("@tcir_parallel")
                && arm_on.contains("@tr_1000_st(")
                && arm_on.contains("@tr_1000_tso("),
            "TC_TSO=on must emit TSO split on aarch64:\n{arm_on}"
        );
        let wasm_on = &on_out["t_1000.ll-wasm32"];
        assert!(
            wasm_on.contains("@tcir_parallel")
                && wasm_on.contains("load atomic i32")
                && wasm_on.contains("store atomic i32"),
            "TC_TSO=on must emit TSO ordering on wasm32:\n{wasm_on}"
        );
    }
}
