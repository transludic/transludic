//! The memory scan passes over the image's headers (WindowsModule::headers): a dword there
//! that reads as a code address is no stored pointer. The module is set by hand
//! (exe_tests_scan_headers.rs has the loader's side); the code is two rets.

use super::tests_tables::{Layout, layout_of};
use super::{EntryPoint, Gather, IP, Traverse};
use crate::{Module, State, WindowsModule};

/// The headers: 0x400 bytes of the page mapped at the image base.
const HEADERS: std::ops::Range<u32> = 0x40_0000..0x40_0400;
/// A ret that only a scanned dword leads to.
const RET: u32 = 0x40_1100;

/// A 32-bit Windows module with its header page at 0x400000, .text at 0x401000 (a ret, the
/// entry point, and the ret at RET) and .data at 0x402000; the dword RET lies at `at`. The
/// blocks discovery ends with, the memory scan on.
fn scan(at: u32, headers: std::ops::Range<u32>) -> Layout {
    let mut state = State::default();
    state.module = Module::Windows(WindowsModule {
        bits: 32,
        entry_point: 0x40_1000,
        code_memory: 0x40_1000..0x40_2000,
        headers,
        ..Default::default()
    });
    for (name, base) in [
        ("exe header", 0x40_0000),
        (".text", 0x40_1000),
        (".data", 0x40_2000),
    ] {
        state.mem.reserve(name.into(), base, 0x1000);
    }
    state.mem.write_bytes(0x40_1000, &[0xc3]);
    state.mem.write_bytes(RET, &[0xc3]);
    state.mem.write_bytes(at, &RET.to_le_bytes());
    let g = Gather {
        scan_immediates: false,
        scan_memory: true,
        scan_prologues: false,
        entry_points: vec![EntryPoint::Single(IP::Flat(0x40_1000))],
        candidates: Vec::new(),
    };
    let mut t = Traverse::new(&state, &g);
    t.discover();
    layout_of(t.blocks.iter())
}

/// No dword with a byte of the headers is read: the ret is found from a dword that starts
/// where the headers end, later in the header page (what the file holds there) and in .data,
/// and from none in the headers.
#[test]
fn the_memory_scan_passes_over_the_headers() {
    for (at, found) in [
        (0x40_0000u32, false),
        (0x40_0048, false),
        (0x40_03fc, false),
        (0x40_03fd, false),
        (0x40_03ff, false),
        (0x40_0400, true),
        (0x40_0800, true),
        (0x40_2010, true),
    ] {
        let layout = scan(at, HEADERS);
        assert_eq!(layout.contains_key(&RET), found, "{at:x}");
        assert!(layout.contains_key(&0x40_1000), "{at:x}");
    }
}

/// A module that names no headers (a DOS-hosted LE image) has every mapping read.
#[test]
fn a_module_without_headers_is_as_before() {
    let layout = scan(0x40_0048, 0..0);
    assert!(layout.contains_key(&RET));
}
