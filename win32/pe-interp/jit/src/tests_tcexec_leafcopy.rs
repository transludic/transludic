//! A leaf's copy in its caller's module goes on in the leaf's own module where its plan
//! doesn't hold (llvm_body.rs `enter_mid`). The body it names there has to be one the target
//! has, and to list the pc the copy hands it: tc keeps an entry only for what other functions
//! can enter (codegen/kept.rs), and it knows nothing of the copies.

use std::collections::{BTreeSet, HashMap};

use iced_x86::code_asm::*;

use crate::calls::{ARM64, WASM32, X86_64};
use crate::tests_tcexec_fns::{CODE, SPAN, b, lower_leaf};
use crate::tests_tcexec_kept::switches;
use crate::{ir, llvm};

const LEAF: u32 = CODE + SPAN;

/// The constant `pc` argument of each jump in `text` to the body `name`.
fn handed_to(text: &str, name: &str) -> BTreeSet<u32> {
    let to = format!(" @{name}(");
    text.lines()
        .filter(|l| l.contains(" musttail call "))
        .filter_map(|l| {
            let args = l.split_once(&to)?.1.split(')').next()?;
            let mut items = args.split(',').map(str::trim);
            // In every Row's parameter list, `pc` immediately follows `ptr %st, ptr %mem`.
            let _st = items.find(|a| a.starts_with("ptr "))?;
            let _mem = items.next()?;
            let pc = items.next()?;
            pc.split_whitespace()
                .last()?
                .parse::<i32>()
                .ok()
                .map(|v| v as u32)
        })
        .collect()
}

/// The byte lookup of tests_tcexec_ranges.rs, whose copy gives up where an address wraps.
#[test]
fn a_leaf_lists_the_entries_its_copies_go_on_at() {
    let caller = b(|a| {
        a.push(ebp)?;
        a.call(LEAF as u64)?;
        a.pop(ebp)?;
        a.ret()
    });
    let leaf = b(|a| {
        let mut again = a.create_label();
        a.mov(ecx, edi)?;
        a.sub(esi, edi)?;
        a.mov(ebp, 8)?;
        a.set_label(&mut again)?;
        a.movzx(eax, byte_ptr(esi + ecx))?;
        a.mov(al, byte_ptr(ebx + eax))?;
        a.mov(byte_ptr(ecx), al)?;
        a.dec(ecx)?;
        a.dec(ebp)?;
        a.jnz(again)?;
        a.ret()
    });
    let regions = [lower_leaf(CODE, caller), lower_leaf(LEAF, leaf)];
    let by_pc: HashMap<u32, &ir::Region> = regions.iter().map(|r| (r.pc, r)).collect();
    let resolve = |pc: u32| Some(format!("tcc_{pc:x}"));
    let starts = regions.iter().map(|r| (r.pc, BTreeSet::from([r.pc])));
    let mut plan = llvm::Indirect::new(&regions, &[], |_| true);
    plan.kept = Some(starts.collect());
    for row in [&X86_64, &ARM64, &WASM32] {
        let [user, own] = regions
            .each_ref()
            .map(|r| llvm::module_tc_body(r, &by_pc, &resolve, &plan, row));
        let name = if row.mid_apart { "tm" } else { "tr" };
        let handed = handed_to(&user, &format!("{name}_{LEAF:x}"));
        assert!(!handed.is_empty(), "{}: no copy gives up: {user}", row.arch);
        let listed: BTreeSet<u32> = switches(&own).into_iter().flatten().collect();
        assert!(
            handed.is_subset(&listed),
            "{}: entered at {handed:x?}, lists {listed:x?}",
            row.arch
        );
    }
}
