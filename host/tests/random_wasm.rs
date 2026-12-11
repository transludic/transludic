//! host::random_bytes on the web's path (crypto.getRandomValues through the wasm-bindgen glue),
//! run by wasm-bindgen-test-runner under node (tools/test-infra.sh: once as a plain wasm, once
//! built with +atomics, where the wasm memory is a SharedArrayBuffer and the bytes are copied
//! into it from an unshared array).
#![cfg(target_family = "wasm")]

use wasm_bindgen::JsCast;
use wasm_bindgen_test::wasm_bindgen_test;

/// Two draws differ and aren't all zero.
#[wasm_bindgen_test]
fn draws_differ() {
    let (mut a, mut b) = ([0u8; 32], [0u8; 32]);
    assert!(host::random_bytes(&mut a));
    assert!(host::random_bytes(&mut b));
    assert_ne!(a, b);
    assert_ne!(a, [0; 32]);
}

/// A fill longer than one getRandomValues call (65536 bytes, its limit) completes and reaches
/// the end of the buffer; an empty one is fine.
#[wasm_bindgen_test]
fn fill_past_64k() {
    let mut big = vec![0u8; 65536 * 2 + 100];
    assert!(host::random_bytes(&mut big));
    for part in big.chunks(65536) {
        assert!(
            part.iter().rev().take(64).any(|&x| x != 0),
            "a chunk left zero"
        );
    }
    assert!(host::random_bytes(&mut []));
}

/// The memory the bytes land in: shared (a SharedArrayBuffer) in the +atomics build, the web's
/// configuration, where getRandomValues refuses views; the copy from the unshared array works.
#[wasm_bindgen_test]
fn into_wasm_memory() {
    let memory = wasm_bindgen::memory();
    let buffer = js_sys::Reflect::get(&memory, &"buffer".into()).unwrap();
    let shared = buffer.is_instance_of::<js_sys::SharedArrayBuffer>();
    #[cfg(target_feature = "atomics")]
    assert!(shared, "an +atomics build's memory is shared");
    #[cfg(not(target_feature = "atomics"))]
    let _ = shared;
    let mut buf = [0u8; 4096];
    assert!(host::random_bytes(&mut buf));
    assert!(buf.iter().any(|&x| x != 0));
}
