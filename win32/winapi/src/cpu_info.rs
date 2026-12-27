// SPDX-License-Identifier: Apache-2.0
//! The processor as winapi reports it to the program: its speed, and what the program's own
//! cpuid says it is (the strings of the registry's processor key).

use runtime::Context;

/// The processor's speed in MHz, wherever it is reported (the registry's ~MHz, powrprof's
/// MaxMhz, CurrentMhz and MhzLimit, DxDiag's): the rate rdtsc counts at. A program turns
/// rdtsc's ticks into time with the speed it reads, so the two must agree. runtime's rdtsc is a
/// nanosecond clock (runtime/src/lib.rs, `TSC`), 1 GHz; this must follow it.
pub const TSC_MHZ: u32 = 1000;

#[cfg(test)]
#[path = "kernel32/tests_tsc_rate.rs"]
mod tests_tsc_rate;

/// What cpuid says the program runs on.
pub(crate) struct Processor {
    /// Leaf 0's vendor string.
    pub(crate) vendor: String,
    /// "x86 Family F Model M Stepping S" ("Intel64 Family ..." for a 64-bit program), from
    /// leaf 1's signature. The spelling is the one
    /// tools/wineprobe/advapi32_processor.c recorded; there a 32-bit program reads "Intel64"
    /// too, the system being 64-bit. "x86" for a 32-bit program is our choice.
    pub(crate) identifier: String,
    /// The processor's name. cpuid has no brand string (leaves 0x8000_0002-4), so this is the
    /// identifier and the vendor.
    pub(crate) name: String,
}

pub(crate) fn processor(ctx: &mut Context) -> Processor {
    let [_, ebx, ecx, edx] = cpuid(ctx, 0);
    let vendor: String = [ebx, edx, ecx]
        .iter()
        .flat_map(|r| r.to_le_bytes())
        .map(char::from)
        .collect();
    let [signature, ..] = cpuid(ctx, 1);
    // The signature's fields (CPUID's processor signature): the extended family counts for
    // family 15, the extended model for families 6 and 15.
    let base_family = (signature >> 8) & 0xf;
    let extended_family = if base_family == 0xf {
        (signature >> 20) & 0xff
    } else {
        0
    };
    let family = base_family.saturating_add(extended_family);
    let extended_model = if base_family == 6 || base_family == 0xf {
        (signature >> 16) & 0xf
    } else {
        0
    };
    let model = (extended_model << 4) | ((signature >> 4) & 0xf);
    let stepping = signature & 0xf;
    let architecture = if ctx.cpu.long_mode() {
        "Intel64"
    } else {
        "x86"
    };
    let identifier = format!("{architecture} Family {family} Model {model} Stepping {stepping}");
    let name = format!("{identifier}, {vendor}");
    Processor {
        vendor,
        identifier,
        name,
    }
}

/// eax, ebx, ecx and edx of the cpuid the program executes for `leaf`; its registers are left
/// as they were.
fn cpuid(ctx: &mut Context, leaf: u32) -> [u32; 4] {
    #[cfg(feature = "x64")]
    if ctx.cpu.long_mode() {
        let r = &ctx.cpu64.regs;
        let saved = (r.rax, r.rbx, r.rcx, r.rdx);
        ctx.cpu64.regs.rax = u64::from(leaf);
        ctx.cpuid64();
        let r = &mut ctx.cpu64.regs;
        let result = [r.rax as u32, r.rbx as u32, r.rcx as u32, r.rdx as u32];
        (r.rax, r.rbx, r.rcx, r.rdx) = saved;
        return result;
    }
    // 32-bit programs: with the x64 feature they are translated with tc --sse (cpuid_sse2), as
    // kernel32's IsProcessorFeaturePresent assumes (kernel32/vista.rs).
    runtime::cpuid_leaf(cfg!(feature = "x64"), leaf)
}
