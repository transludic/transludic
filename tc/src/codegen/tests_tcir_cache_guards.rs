//! Calls through a pointer that a profile predicted (CodeGen::call_guards) in the modules tc
//! writes for x86-64 and wasm, where a predicted target is called by its body (`tr_X`): which
//! of the profile's entries become such a call.

use super::*;

#[test]
fn only_valid_predictions_are_called_by_their_bodies() {
    // call eax / add eax, 1 / ret
    let caller = |pc| region(pc, &[0xff, 0xd0, 0x83, 0xc0, 1, 0xc3]);
    // Site -> what the profile says was called there -> what may be called directly.
    let sites: [(u32, &[u32], &[u32]); 9] = [
        (0x4000, &[0x1000], &[0x1000]),
        (0x4100, &[0x1000, 0x3000], &[0x1000, 0x3000]),
        (0x4200, &[0x1002], &[]),               // the middle of a function
        (0x4300, &[0x1200], &[]),               // left out as cold
        (0x4400, &[0x1800], &[]),               // no code there: another build's profile
        (0x4500, &[0x1600], &[]),               // rewritten as it runs: stayed in Rust mode
        (0x4600, &[0x1000, 0x1200], &[0x1000]), // one of the two
        (0x4700, &[], &[]),                     // not in the profile
        (0x4800, &[0x3000], &[0x1000]),         // call 1000: its own target
    ];
    let mut regions = vec![a(), c(), region(0x1200, &[0x40, 0xc3])];
    regions.extend(sites[..8].iter().map(|s| caller(s.0)));
    // From 0x4805: 0x1000 - 0x4805 = -0x3805.
    regions.push(region(0x4800, &[0xe8, 0xfb, 0xc7, 0xff, 0xff, 0xc3]));
    let mut owner: std::collections::BTreeMap<u32, u32> =
        regions.iter().map(|r| (r.pc, r.pc)).collect();
    owner.extend([(0x1002, 0x1000), (0x1600, 0x1600)]);
    let part = crate::codegen::func::Partition {
        jump_targets: Default::default(),
        incomplete_jumps: Default::default(),
        trimmed_jump_targets: Default::default(),
        funcs: Vec::new(),
        owner,
        emitted_blocks: 0,
        split: Default::default(),
    };
    let d = std::env::temp_dir().join(format!("tc-ir-guards-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    let (state, _) = crate::codegen::tests_tcdos::instrs32(&[]);
    let mut cg = crate::codegen::CodeGen::new(&state, false, false, false);
    cg.call_guards = (sites.iter())
        .filter(|s| !s.1.is_empty())
        .map(|s| (s.0, s.1.to_vec()))
        // A site where no code is.
        .chain([(0x9200, vec![0x1000])])
        .collect();
    cg.cold.insert(0x1200);
    let mut ir = crate::codegen::tcir::Ir::default();
    ir.regions = regions;
    cg.finish_ir(d.to_str().unwrap(), &ir, &part, None).unwrap();
    for (site, _, want) in sites {
        for arch in ["x86_64", "aarch64", "wasm32"] {
            let path = d.join(format!("ir/t_{site:x}.ll-{arch}"));
            let text = std::fs::read_to_string(path).unwrap();
            // What the module calls by a body, itself apart (its own entry calls that).
            let mut called: Vec<u32> = (text.lines())
                .filter(|l| l.contains(" call ") || l.trim_start().starts_with("call "))
                .filter_map(|l| l.split_once("@tr_")?.1.split_once('('))
                .filter_map(|(pc, _)| u32::from_str_radix(pc, 16).ok())
                .filter(|&pc| pc != site)
                .collect();
            called.sort();
            called.dedup();
            if site == 0x4800 {
                // The direct call is made as if the profile said nothing.
                assert!(!called.contains(&0x3000), "{site:x} {arch}: {called:x?}");
                assert!(
                    !text.contains("@tcir_call(") && !text.contains("@tr_via("),
                    "{site:x} {arch}: {text}"
                );
                continue;
            }
            assert_eq!(called, want, "{site:x} {arch}: {text}");
            // Any other target goes through the runtime (shared `@tr_via` on x86-64/ARM64,
            // `@tcir_call` on wasm32), once per body variant (1 unsplit, or 3 when ARM64 TSO
            // emits `_st` + `_tso` + `_mid` OSR clones).
            let runtime_sym = if arch == "x86_64" || arch == "aarch64" {
                "@tr_via("
            } else {
                "@tcir_call("
            };
            let other = text.lines().filter(|l| l.contains("= call"));
            let other = other.filter(|l| l.contains(runtime_sym)).count();
            let variants = if text.contains(&format!("@tr_{site:x}_tso(")) {
                2 + usize::from(text.contains(&format!("@tm_{site:x}(")))
            } else {
                1
            };
            assert_eq!(other, variants, "{site:x} {arch}: {text}");
        }
    }
    std::fs::remove_dir_all(&d).unwrap();
}
