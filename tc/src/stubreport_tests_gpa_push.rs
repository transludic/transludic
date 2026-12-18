//! GetProcAddress's name argument as the stub report reads it from a block's pushes (issue 2162),
//! and the status of a name whose builtin only ignores its arguments (issue 2163).

use super::*;

/// Decodes 32-bit code at `ip`.
fn decode(bytes: &[u8], ip: u64) -> Vec<iced_x86::Instruction> {
    let mut d = iced_x86::Decoder::with_ip(32, bytes, ip, iced_x86::DecoderOptions::NONE);
    let mut v = Vec::new();
    while d.can_decode() {
        v.push(d.decode());
    }
    v
}

/// CrySystem.dll 0x36503dec..0x36503e03 (Crysis SP demo), as bytes: push the function's name,
/// push "kernel32", call [GetModuleHandleA], push eax, call [GetProcAddress].
const CRYSYSTEM_PROBE: &[u8] = &[
    0x68, 0xa8, 0x57, 0x6b, 0x36, // push 0x366b57a8 ("GetSystemWow64DirectoryA")
    0x68, 0x9c, 0x57, 0x6b, 0x36, // push 0x366b579c ("kernel32")
    0xff, 0x15, 0x58, 0x52, 0x6b, 0x36, // call [0x366b5258] (GetModuleHandleA)
    0x50, // push eax
    0xff, 0x15, 0x0c, 0x52, 0x6b, 0x36, // call [0x366b520c] (GetProcAddress)
];

/// Runs the instructions through PushTrack, each call to the IAT slot of `callee`.
fn track(code: &[u8], callee: impl Fn(u32) -> Option<(&'static str, &'static str)>) -> PushTrack {
    let mut t = PushTrack::default();
    for x in decode(code, 0x3650_3dec) {
        let c = abs_mem(&x).and_then(&callee);
        t.step(&x, c);
    }
    t
}

fn crysystem_iat(a: u32) -> Option<(&'static str, &'static str)> {
    match a {
        0x366b_5258 => Some(("kernel32", "GetModuleHandleA")),
        0x366b_520c => Some(("kernel32", "GetProcAddress")),
        _ => None,
    }
}

#[test]
fn name_is_read_past_get_module_handle() {
    let t = track(CRYSYSTEM_PROBE, crysystem_iat);
    // GetModuleHandleA popped "kernel32": the name is the push before `push eax`.
    assert_eq!(t.gpa_name(), Some(0x366b_57a8));
}

#[test]
fn load_library_and_wide_forms_pop_their_argument_too() {
    for f in [
        "GetModuleHandleA",
        "GetModuleHandleW",
        "LoadLibraryA",
        "LoadLibraryW",
    ] {
        assert_eq!(stdcall_pops("kernel32", f), 1, "{f}");
    }
    // A call whose stack effect isn't known leaves the pushes as they were.
    assert_eq!(stdcall_pops("kernel32", "GetProcAddress"), 0);
    assert_eq!(stdcall_pops("user32", "GetModuleHandleA"), 0);
    let t = track(CRYSYSTEM_PROBE, |a| {
        crysystem_iat(a).map(|(d, f)| {
            if f == "GetModuleHandleA" {
                ("kernel32", "LoadLibraryA")
            } else {
                (d, f)
            }
        })
    });
    assert_eq!(t.gpa_name(), Some(0x366b_57a8));
}

#[test]
fn unknown_call_keeps_the_pushes() {
    // The same code with the first call's slot unknown: nothing is popped, and the name read is
    // the module-name push, as before the fix.
    let t = track(CRYSYSTEM_PROBE, |a| {
        (a == 0x366b_520c).then_some(("kernel32", "GetProcAddress"))
    });
    assert_eq!(t.gpa_name(), Some(0x366b_579c));
}

#[test]
fn plain_two_push_call_reads_the_first_push() {
    // push name; push hmod (a register loaded with a constant); call [GetProcAddress].
    let code = [
        0x68, 0x00, 0x10, 0x40, 0x00, // push 0x401000
        0xb8, 0x00, 0x00, 0x00, 0x10, // mov eax, 0x10000000
        0x50, // push eax
    ];
    let t = track(&code, |_| None);
    assert_eq!(t.gpa_name(), Some(0x0040_1000));
}

/// A builtin that ignores its arguments (the derive's IGNORES/IGNORES_FAILS heuristic) is
/// reported as "builtin-ignores", which the gate counts and doesn't fail, as it does for
/// imports of that kind; a stub on a path stays builtin-partial-stub (issue 2163). This is the
/// mapping the report uses for every GetProcAddress name a builtin has.
#[test]
fn ignores_kind_is_not_a_partial_stub() {
    use winapi::stub_kind as k;
    assert_eq!(
        gpa_builtin_status(Class::Partial(k::IGNORES)),
        "builtin-ignores"
    );
    assert_eq!(
        gpa_builtin_status(Class::Partial(k::IGNORES_FAILS)),
        "builtin-ignores-fails"
    );
    for kind in [k::PARTIAL_STUB, k::PARTIAL_TODO, k::PARTIAL_PANIC] {
        assert_eq!(
            gpa_builtin_status(Class::Partial(kind)),
            "builtin-partial-stub"
        );
    }
    assert_eq!(gpa_builtin_status(Class::Stub(k::EXPLICIT)), "builtin-stub");
    assert_eq!(gpa_builtin_status(Class::Implemented), "resolves");
    assert!(gpa_builtin_status(Class::Missing).starts_with("builtin-missing"));
}

fn imp(dll: &str, func: &str, iat: u32) -> Imp {
    Imp {
        dll: dll.into(),
        func: func.into(),
        iat,
        addr: 0,
        module: false,
        data: false,
        stat: true,
    }
}

/// CrySystem's IAT as the report builds it (summarize): its imports, their slots, and which one
/// is GetProcAddress.
struct Fixture {
    imports: Vec<Imp>,
    iat: HashMap<u32, usize>,
    gpa: HashSet<usize>,
    gpa_regs: HashSet<Register>,
}

impl Fixture {
    fn crysystem() -> Self {
        let imports = vec![
            imp("kernel32", "GetModuleHandleA", 0x366b_5258),
            imp("kernel32", "GetProcAddress", 0x366b_520c),
        ];
        let iat = imports
            .iter()
            .enumerate()
            .map(|(k, i)| (i.iat, k))
            .collect();
        Fixture {
            imports,
            iat,
            gpa: HashSet::from([1]),
            gpa_regs: HashSet::new(),
        }
    }

    /// The GetProcAddress sites the report reads in `code` (a block at 0x36503dec).
    fn sites(&self, code: &[u8]) -> Vec<(u32, String)> {
        let scan = GpaScan {
            iat: &self.iat,
            imports: &self.imports,
            gpa: &self.gpa,
            gpa_regs: &self.gpa_regs,
        };
        let insts = decode(code, 0x3650_3dec);
        scan.sites(0x3650_3dec, insts.iter(), |a| match a {
            0x366b_57a8 => Some("GetSystemWow64DirectoryA".into()),
            0x366b_579c => Some("kernel32".into()),
            _ => None,
        })
        .into_iter()
        .map(|(ip, name, _)| (ip, name))
        .collect()
    }
}

/// The report's own scan (IAT slot to import to the push tracker) reads CrySystem's name past
/// its GetModuleHandleA("kernel32") call, not the module name (issue 2162).
#[test]
fn report_reads_the_name_past_get_module_handle() {
    let f = Fixture::crysystem();
    assert_eq!(
        f.sites(CRYSYSTEM_PROBE),
        [(0x3650_3dfd, "GetSystemWow64DirectoryA".to_string())]
    );
}

/// MSVC hoists the IAT load out of the calls: `mov esi, [GetModuleHandleA]` between the pushes
/// isn't a call, so it takes nothing off the stack.
#[test]
fn a_load_of_the_get_module_handle_slot_pops_nothing() {
    let code = [
        0x68, 0xa8, 0x57, 0x6b, 0x36, // push 0x366b57a8 ("GetSystemWow64DirectoryA")
        0x8b, 0x35, 0x58, 0x52, 0x6b, 0x36, // mov esi, [0x366b5258] (GetModuleHandleA)
        0x57, // push edi (the module handle)
        0xff, 0x15, 0x0c, 0x52, 0x6b, 0x36, // call [0x366b520c] (GetProcAddress)
    ];
    let f = Fixture::crysystem();
    assert_eq!(
        f.sites(&code),
        [(0x3650_3df8, "GetSystemWow64DirectoryA".to_string())]
    );
}
