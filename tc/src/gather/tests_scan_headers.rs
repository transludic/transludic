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

/// Dwords overlapping an IAT slot hold import pointers, not local code pointers.
#[test]
fn the_memory_scan_ignores_iat_slots() {
    const IAT: u32 = 0x40_2010;
    for (at, found) in [
        (IAT - 4, true),
        (IAT - 3, false),
        (IAT - 1, false),
        (IAT, false),
        (IAT + 1, false),
        (IAT + 3, false),
        (IAT + 4, true),
    ] {
        let mut state = State::default();
        state.module = Module::Windows(WindowsModule {
            bits: 32,
            entry_point: 0x40_1000,
            code_memory: 0x40_1000..0x40_2000,
            headers: HEADERS,
            imports: vec![crate::Import {
                dll: "kernel32".into(),
                func: "GetTickCount".into(),
                iat_addr: IAT,
                addr: 0x40_3000,
                data: false,
                module: false,
            }],
            ..Default::default()
        });
        for (name, base) in [
            ("exe header", 0x40_0000),
            (".text", 0x40_1000),
            (".rdata", 0x40_2000),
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
        let layout = layout_of(t.blocks.iter());
        assert_eq!(layout.contains_key(&RET), found, "{at:x}");
    }
}

/// A real function pointer in a later section (`.data`) is decoded before a coincidental
/// mid-instruction dword in an earlier section (`.rdata`, such as an ASCII string tail), so the
/// real function covers the mid-instruction address and prevents it from being decoded.
#[test]
fn the_memory_scan_decodes_function_starts_before_mid_instruction_hits() {
    const FUNC: u32 = 0x40_1100;
    const MID: u32 = FUNC + 1;
    // Both aligned and unaligned coincidences in `.rdata` must lose to the real pointer in `.data`.
    for bogus_at in [0x40_2000u32, 0x40_2001u32] {
        let mut state = State::default();
        state.module = Module::Windows(WindowsModule {
            bits: 32,
            entry_point: 0x40_1000,
            code_memory: 0x40_1000..0x40_2000,
            headers: HEADERS,
            ..Default::default()
        });
        for (name, base) in [
            ("exe header", 0x40_0000),
            (".text", 0x40_1000),
            (".rdata", 0x40_2000),
            (".data", 0x40_3000),
        ] {
            state.mem.reserve(name.into(), base, 0x1000);
        }
        state.mem.write_bytes(0x40_1000, &[0xc3]);
        // Pad with int3 before FUNC so `follows_function_end(FUNC)` holds, and put a 5-byte
        // `mov eax, imm32; ret` whose interior bytes at MID also decode as valid instructions.
        state.mem.write_bytes(FUNC - 16, &[0xcc; 16]);
        state
            .mem
            .write_bytes(FUNC, &[0xb8, 0x40, 0x40, 0x40, 0x40, 0xc3]);
        // Earlier mapping holds the coincidental mid-instruction dword; later mapping holds FUNC.
        state.mem.write_bytes(bogus_at, &MID.to_le_bytes());
        state.mem.write_bytes(0x40_3000, &FUNC.to_le_bytes());
        let g = Gather {
            scan_immediates: false,
            scan_memory: true,
            scan_prologues: false,
            entry_points: vec![EntryPoint::Single(IP::Flat(0x40_1000))],
            candidates: Vec::new(),
        };
        let mut t = Traverse::new(&state, &g);
        t.discover();
        let layout = layout_of(t.blocks.iter());
        assert!(layout.contains_key(&FUNC), "bogus_at={bogus_at:x}");
        assert!(
            !layout.contains_key(&MID),
            "mid-instruction hit decoded at bogus_at={bogus_at:x}: {layout:?}"
        );
    }
}
