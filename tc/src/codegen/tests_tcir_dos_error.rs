//! What IR mode doesn't lower in a DOS module is an error naming every place (tcir_dos.rs;
//! deusex-web issue 2852).

use std::collections::{BTreeSet, HashMap};

use super::CodeGen;
use super::func::{Func, Partition};
use super::tcir_dos::Refused;
use crate::{Module, State, WindowsModule};

/// Two functions with three instructions no DOS module's IR takes (the second function's block
/// goes on after one of them), and one that is lowered: all three are listed, by function and
/// address, each with its text; nothing of the third function is.
#[test]
fn every_place_is_listed() {
    super::SSE32.store(true, std::sync::atomic::Ordering::Relaxed); // as gen32: tests share it
    let state = State {
        module: Module::Windows(WindowsModule {
            bits: 32,
            flat_dos: true,
            ..Default::default()
        }),
        ..Default::default()
    };
    let code: [(u32, &[u8]); 4] = [
        // verr ax; ret
        (0x1000, &[0x0f, 0x00, 0xe0, 0xc3]),
        // inc eax; verw bx; je +0
        (0x1100, &[0x40, 0x0f, 0x00, 0xeb, 0x74, 0x00]),
        // a 16-bit ret
        (0x1106, &[0x66, 0xc3]),
        (0x1200, &[0xc3]),
    ];
    let blocks = super::tests::blocks32(&code);
    let func = |entry: u32, b: &[u32]| Func {
        entry,
        blocks: b.iter().copied().collect::<BTreeSet<_>>(),
    };
    let funcs = vec![
        func(0x1000, &[0x1000]),
        func(0x1100, &[0x1100, 0x1106]),
        func(0x1200, &[0x1200]),
    ];
    let owner = funcs
        .iter()
        .flat_map(|f| f.blocks.iter().map(|&b| (b, f.entry)))
        .collect();
    let part = Partition {
        jump_targets: HashMap::new(),
        funcs,
        owner,
        emitted_blocks: 4,
        split: Default::default(),
    };
    let cg = CodeGen::new(&state, false, false, false);
    let mut refused = Refused::default();
    assert_eq!(refused.error(), None);
    for f in &part.funcs {
        if let Err(why) = cg.try_ir(f, &part, &blocks) {
            refused.add(f, &blocks, why);
        }
    }
    let e = refused.error().expect("an error");
    let places: Vec<&str> = e.lines().skip(1).map(str::trim).collect();
    assert_eq!(
        places,
        [
            "verr ax at 1000 in function 1000: unsupported",
            "verw bx at 1101 in function 1100: unsupported",
            "retw at 1106 in function 1100: control flow",
        ],
        "{e}"
    );
    // A whole function's reason has no instruction.
    refused.add(&part.funcs[2], &blocks, ("verify", None));
    let e = refused.error().unwrap();
    assert!(e.ends_with("\n  verify: functions 1200"), "{e}");
}
