//! Self-modifying code that rewrites instructions, not only their operands (crate::SmcSite,
//! found by detect_smc in lib.rs; issue 1591). At a site, the translation checks the guest bytes
//! that decide which instructions run there (prefixes, opcode, ModRM, SIB: displacements and
//! immediates are read from memory in patched code anyway, see smc_offsets) and runs the
//! translation of the variant they match: the original, or one a constant store of the program
//! makes. Other bytes run in the interpreter (translation_gap, which reports each site once).
//!
//! Function mode's analyses only see the original instructions, so they treat every
//! instruction of a site as reading and writing every register but esp (`in_site`, as a DOS
//! `int`), and a variant is translated only if it stays out of what else they track: no
//! control flow, no stack or frame-pointer access, no x87/MMX/SSE, no segment registers.

use super::CodeGen;
use crate::{Instr, SmcSite};
use std::cell::RefCell;

thread_local! {
    /// The [start, end) of each site, sorted, for the analyses' `in_site` (per thread, like
    /// FLAT_DOS: CodeGen::new sets it on the thread that generates).
    static SITES: RefCell<Vec<(u32, u32)>> = const { RefCell::new(Vec::new()) };
}

pub(super) fn set_site_ips(sites: &[SmcSite]) {
    SITES.with(|s| *s.borrow_mut() = sites.iter().map(|x| (x.start, x.end)).collect());
}

/// Whether `ip` lies in a rewritten-instruction site: the instruction there may be another
/// one at run time, using any register.
pub(super) fn in_site(ip: u32) -> bool {
    SITES.with(|s| {
        let s = s.borrow();
        let k = s.partition_point(|&(start, _)| start <= ip);
        k > 0 && ip < s[k - 1].1
    })
}

/// How an instruction at a site is generated.
pub(super) enum SiteEmit<'s> {
    /// Not at a site, or inside one already handled.
    None,
    /// The site starts here and its `n` instructions are all in this block: a translation per
    /// variant.
    Full(&'s SmcSite, usize),
    /// Only the original translation (the site's instructions aren't all in this block, or
    /// include control flow): check the original bytes from here on, interpreting otherwise.
    Check(&'s SmcSite),
}

/// Whether a variant's instruction can be translated in place of the original.
pub(super) fn variant_ok(x: &iced_x86::Instruction) -> bool {
    use iced_x86::{CpuidFeature as C, Register as R};
    if x.flow_control() != iced_x86::FlowControl::Next
        || x.is_invalid()
        || x.is_stack_instruction()
        || x.has_rep_prefix()
        || x.has_repne_prefix()
        || x.has_lock_prefix()
        || x.segment_prefix() != R::None
    {
        return false;
    }
    let plain = x.cpuid_features().iter().all(|f| {
        matches!(
            f,
            C::INTEL8086
                | C::INTEL8086_ONLY
                | C::INTEL186
                | C::INTEL286
                | C::INTEL386
                | C::INTEL486
                | C::CMOV
        )
    });
    if !plain
        || matches!(
            x.mnemonic(),
            iced_x86::Mnemonic::In | iced_x86::Mnemonic::Out
        )
    {
        return false;
    }
    let frame = |r: R| matches!(r.full_register32(), R::ESP | R::EBP);
    if (0..x.op_count()).any(|i| x.op_kind(i) == iced_x86::OpKind::Memory)
        && (frame(x.memory_base()) || frame(x.memory_index()))
    {
        return false;
    }
    let mut info = iced_x86::InstructionInfoFactory::new();
    // A memory operand reads its segment register (ds, or ss/es by default; overrides are
    // refused above): that's the same in every variant.
    info.info(x).used_registers().iter().all(|u| {
        let r = u.register();
        (r.is_segment_register() && u.access() == iced_x86::OpAccess::Read)
            || (r.is_gpr()
                && r.size() <= 4
                && !(frame(r) && u.access() != iced_x86::OpAccess::Read))
    })
}

impl<'a> CodeGen<'a> {
    fn smc_site(&self, ip: u32) -> Option<&'a SmcSite> {
        let s: &'a [SmcSite] = self.smc_sites;
        let k = s.partition_point(|x| x.start <= ip);
        (k > 0 && ip < s[k - 1].end).then(|| &s[k - 1])
    }

    /// How to generate `instrs[k]`, the first of its block when k == 0.
    pub(super) fn smc_emit(&self, instrs: &[Instr], k: usize) -> SiteEmit<'a> {
        let ip = instrs[k].iced.ip32();
        let Some(site) = self.smc_site(ip) else {
            return SiteEmit::None;
        };
        if ip != site.start {
            return if k == 0 {
                SiteEmit::Check(site)
            } else {
                SiteEmit::None
            };
        }
        let mut at = ip;
        for (n, i) in instrs[k..].iter().enumerate() {
            if i.iced.ip32() != at
                || i.iced.flow_control() != iced_x86::FlowControl::Next
                || i.hint.is_some()
            {
                break;
            }
            at = i.iced.next_ip32();
            if at == site.end {
                return SiteEmit::Full(site, n + 1);
            }
            if at > site.end {
                break;
            }
        }
        SiteEmit::Check(site)
    }

    /// The bytes of `site`'s original from `ip` on that decide its instructions, for the IR
    /// (`front::Formed::with_checks`).
    pub(super) fn smc_byte_checks(&self, site: &SmcSite, ip: u32) -> Vec<crate::front::ByteCheck> {
        match site.variants.first() {
            Some(bytes) => self.byte_checks(site, bytes, ip),
            None => Vec::new(),
        }
    }

    /// `gen_smc_site`'s and `smc_retargets`' variants for the IR (jit
    /// front::Formed::with_versions): those of the `n` instructions `orig` starts with (0: only
    /// a branch's other targets, where `inside` has them) that can be translated. The others
    /// run in the interpreter, as in Rust mode.
    pub(super) fn smc_versions(
        &self,
        site: &SmcSite,
        orig: &Instr,
        n: usize,
        inside: impl Fn(u32) -> bool,
    ) -> Option<crate::front::Versions> {
        let ip = orig.iced.ip32();
        let bits = self.module.bitness();
        let mut other = Vec::new();
        for bytes in site.variants.get(1..)? {
            let instrs = if n != 0 {
                let Some(v) = self.smc_variant(site, bytes, orig) else {
                    continue;
                };
                v.iter().map(|i| i.iced).collect()
            } else {
                let to = |b: &[u8]| crate::smc_branch_retarget(&site.variants[0], b, ip, bits);
                if site.start != ip || !to(bytes).is_some_and(&inside) {
                    log::info!("smc: {:x} variant {bytes:02x?} interpreted", site.start);
                    continue;
                }
                let none = iced_x86::DecoderOptions::NONE;
                vec![iced_x86::Decoder::with_ip(bits, bytes, ip.into(), none).decode()]
            };
            *self.smc_overlay.borrow_mut() = Some((site.start, bytes.clone()));
            let patched = instrs
                .iter()
                .filter_map(|i| Some((i.ip32(), crate::front::Patched::of(&self.smc_offsets(i)?))))
                .collect();
            *self.smc_overlay.borrow_mut() = None;
            other.push(crate::front::Version {
                checks: self.byte_checks(site, bytes, site.start),
                instrs,
                patched,
            });
        }
        (!other.is_empty()).then_some(crate::front::Versions {
            len: n.max(1),
            other,
        })
    }

    /// The compares that find `bytes` at `site`, from `ip` on, in the bytes that decide its
    /// instructions.
    fn byte_checks(&self, site: &SmcSite, bytes: &[u8], ip: u32) -> Vec<crate::front::ByteCheck> {
        let fixed = crate::smc_fixed_bytes(bytes, site.start, self.module.bitness());
        let mut out = Vec::new();
        let mut at = ip;
        let mut rest: Vec<(u8, bool)> = bytes.iter().copied().zip(fixed).collect();
        let mut rest = rest.split_off(((ip - site.start) as usize).min(bytes.len()));
        while !rest.is_empty() {
            // A 3-byte rest is two checks: no byte past the site is read.
            let n = match rest.len() {
                1 => 1,
                2 | 3 => 2,
                _ => 4,
            };
            let (mut mask, mut val) = (0u32, 0u32);
            for (k, (b, f)) in rest.drain(..n).enumerate() {
                if f {
                    mask |= 0xff << (8 * k);
                    val |= (b as u32) << (8 * k);
                }
            }
            if mask != 0 {
                out.push(crate::front::ByteCheck {
                    addr: at,
                    size: n as u8,
                    mask,
                    val,
                });
            }
            at += n as u32;
        }
        out
    }

    /// A variant's instructions, if it can be translated (see `variant_ok`).
    fn smc_variant(&self, site: &SmcSite, bytes: &[u8], like: &Instr) -> Option<Vec<Instr>> {
        let d = iced_x86::Decoder::with_ip(
            self.module.bitness(),
            bytes,
            site.start as u64,
            iced_x86::DecoderOptions::NONE,
        );
        let mut v = Vec::new();
        for x in d {
            if !variant_ok(&x) {
                log::info!("smc: {:x} variant {x} interpreted", site.start);
                return None;
            }
            v.push(Instr {
                ip: like.ip.with_local(x.ip32()),
                iced: x,
                hint: None,
            });
        }
        Some(v)
    }
}
