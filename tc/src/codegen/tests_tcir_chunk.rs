//! tc IR mode, the chunks of a split function: a chunk that jumps to a sibling gets a second
//! module text for x86-64 targets, where the jump is a tail call (theseus-jit llvm_chunk.rs).
//! When that is all the x86-64 text is for, its first line says so and the crate's build.rs
//! compiles it with the generic configuration.

use std::collections::HashMap;
use std::path::Path;

use super::tcir::modules;
use super::tcir_build::{PLAIN_VARIANT, module_sources, native_variant, object_key};
use crate::{front, ir, llvm};

fn decode(pc: u32, bytes: &[u8]) -> Vec<iced_x86::Instruction> {
    let mut d = iced_x86::Decoder::with_ip(32, bytes, pc as u64, 0);
    let mut v = Vec::new();
    while d.can_decode() {
        v.push(d.decode());
    }
    v
}

/// A function at 0x1000 split in two: chunk 0x1000 (`jmp 0x1010`) and chunk 0x1010 (`ret`).
fn chunks() -> [ir::Region; 2] {
    let (a, b) = (decode(0x1000, &[0xeb, 0x0e]), decode(0x1010, &[0xc3]));
    let lower = |pc: u32, code: &[iced_x86::Instruction], other: u32| {
        let blocks = [(pc, code)];
        let f = front::tcfn::form(pc, &blocks)
            .expect("formed")
            .with_chunks(HashMap::from([(other, other)]), 0x1000);
        front::tcfn::lower(&f).0
    };
    [lower(0x1000, &a, 0x1010), lower(0x1010, &b, 0x1000)]
}

/// The first line build.rs looks for is the one the back end writes.
#[test]
fn the_marker_is_the_back_ends() {
    assert_eq!(PLAIN_VARIANT, llvm::PLAIN_VARIANT.as_bytes());
    assert_eq!(PLAIN_VARIANT.last(), Some(&b'\n'));
}

#[test]
fn a_chunk_jump_variant_gets_the_generic_configuration() {
    let d = std::env::temp_dir().join(format!("tc-tcir-chunk-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    // The chunks, and a function whose x86-64 text has a native SSE lowering (cvttss2si; ret).
    let cvt = {
        let code = decode(0x4000, &[0xf3, 0x0f, 0x2c, 0xc0, 0xc3]);
        let blocks = [(0x4000, &code[..])];
        front::tcfn::lower(&front::tcfn::form(0x4000, &blocks).expect("formed")).0
    };
    let [a, b] = chunks();
    let regions = [a, b, cvt];
    let resolve = |pc: u32| (pc != 0x4000).then(|| format!("tcc_{pc:x}"));
    let m: std::collections::BTreeMap<String, String> =
        modules(&regions, &resolve, Default::default()).collect();
    assert_eq!(
        m.keys().collect::<Vec<_>>(),
        [
            "t_1000.ll",
            "t_1000.ll-x86_64",
            "t_1010.ll",
            "t_4000.ll",
            "t_4000.ll-x86_64"
        ]
    );
    // The chunk's x86-64 text: the text for every target with the jump made as a tail call,
    // under the marker.
    let (plain, jumps) = (&m["t_1000.ll"], &m["t_1000.ll-x86_64"]);
    let marker = std::str::from_utf8(PLAIN_VARIANT).unwrap();
    assert!(jumps.starts_with(marker), "{jumps}");
    assert!(jumps.contains("musttail call i64 @t_1010(ptr %st, ptr %mem, i32 4112)"));
    assert!(!plain.contains("musttail") && !plain.contains(marker.trim_end()));
    assert!(!m["t_4000.ll-x86_64"].starts_with(marker));
    for (n, ll) in &m {
        std::fs::write(d.join(n), ll).unwrap();
    }
    // An x86-64 build compiles the variants, any other target the texts for every target.
    assert_eq!(
        module_sources(&d, "x86_64-unknown-linux-gnu"),
        [
            d.join("t_1000.ll-x86_64"),
            d.join("t_1010.ll"),
            d.join("t_4000.ll-x86_64")
        ]
    );
    for target in ["aarch64-apple-darwin", "wasm32-unknown-unknown"] {
        assert_eq!(
            module_sources(&d, target),
            [
                d.join("t_1000.ll"),
                d.join("t_1010.ll"),
                d.join("t_4000.ll")
            ]
        );
    }
    // Only the native lowering's variant gets its configuration.
    let native = |n: &str| native_variant(Path::new(n), m[n].as_bytes());
    assert!(native("t_4000.ll-x86_64"));
    assert!(!native("t_1000.ll-x86_64"));
    assert!(!native("t_1000.ll") && !native("t_4000.ll") && !native("t_1010.ll"));
    // The marker is part of what an object's cache key is made from: the same module without
    // its first line, compiled with the same configuration, is another object.
    let unmarked = &jumps[marker.len()..];
    assert_ne!(
        object_key("config", jumps.as_bytes()),
        object_key("config", unmarked.as_bytes())
    );
    assert_ne!(
        object_key("config", jumps.as_bytes()),
        object_key("config", plain.as_bytes())
    );
    std::fs::remove_dir_all(&d).unwrap();
}
