//! The WMI objects as far as Prey (2006) asks for them. Sources of the expected values, named at
//! each table: Microsoft's pages (IWbemLocator::ConnectServer, IWbemServices::CreateInstanceEnum,
//! IEnumWbemClassObject::Next, Reset, Clone, IWbemClassObject::Get, Win32_VideoController, "WMI
//! Error Constants", "Numbers"), include/wbemcli.idl, and Wine 12's dlls/wbemprox/tests
//! (services.c, query.c). Rows marked "probe" take theirs from tools/wineprobe/wbemprox_chain.c's run
//! under Wine 12. All calls are 32-bit: COM method tables have no 64-bit form.
//!
//! The pages' addresses:
//! - learn.microsoft.com/en-us/windows/win32/api/wbemcli/nf-wbemcli-iwbemlocator-connectserver
//! - learn.microsoft.com/en-us/windows/win32/api/wbemcli/nf-wbemcli-iwbemservices-createinstanceenum
//! - learn.microsoft.com/en-us/windows/win32/api/wbemcli/nf-wbemcli-ienumwbemclassobject-next
//! - learn.microsoft.com/en-us/windows/win32/api/wbemcli/nf-wbemcli-ienumwbemclassobject-reset
//! - learn.microsoft.com/en-us/windows/win32/api/wbemcli/nf-wbemcli-ienumwbemclassobject-clone
//! - learn.microsoft.com/en-us/windows/win32/api/wbemcli/nf-wbemcli-iwbemclassobject-get
//! - learn.microsoft.com/en-us/windows/win32/cimwin32prov/win32-videocontroller
//! - learn.microsoft.com/en-us/windows/win32/wmisdk/wmi-error-constants
//! - learn.microsoft.com/en-us/windows/win32/wmisdk/numbers
//! - learn.microsoft.com/en-us/windows/win32/api/unknwn/nf-unknwn-iunknown-queryinterface(refiid_void)
//! - learn.microsoft.com/en-us/windows/win32/api/combaseapi/nf-combaseapi-cocreateinstance
use super::*;
use crate::test_util::{context, in_own_process};

// include/wbemcli.idl
const WBEM_S_FALSE: u32 = 1;
const WBEM_E_NOT_FOUND: u32 = 0x8004_1002;
const WBEM_E_INVALID_PARAMETER: u32 = 0x8004_1008;
const WBEM_E_NOT_SUPPORTED: u32 = 0x8004_100c;
const WBEM_E_INVALID_NAMESPACE: u32 = 0x8004_100e;
const WBEM_E_INVALID_CLASS: u32 = 0x8004_1010;
const WBEM_E_LOCAL_CREDENTIALS: u32 = 0x8004_1064;
const CIM_STRING: u32 = 8;
const CIM_UINT32: u32 = 19;
const FORWARD_ONLY: u32 = 0x20;
const INFINITE: u32 = 0xffff_ffff;
// HRESULT_FROM_WIN32(RPC_S_SERVER_UNAVAILABLE)
const SERVER_UNAVAILABLE: u32 = 0x8007_06ba;

const RIID: u32 = 0x2000;
const OUT: u32 = 0x2100;
const VAR: u32 = 0x2200;
const TYPE: u32 = 0x2220;
const FLAVOR: u32 = 0x2224;
const COUNT: u32 = 0x2230;
const OBJS: u32 = 0x2240;
const STR: u32 = 0x3000;
const STR2: u32 = 0x3200;
const SENTINEL: u32 = 0xdead_beef;

fn guid_bytes(v: u128) -> [u8; 16] {
    let mut b = [0u8; 16];
    let le = ((v >> 96) as u32)
        .to_le_bytes()
        .into_iter()
        .chain(((v >> 80) as u16).to_le_bytes())
        .chain(((v >> 64) as u16).to_le_bytes())
        .chain((v as u64).to_be_bytes());
    for (d, s) in b.iter_mut().zip(le) {
        *d = s;
    }
    b
}

/// A plain wide string (no BSTR length before it: what Prey passes), with non-zero bytes in
/// front of it.
fn wide(ctx: &mut Context, at: u32, s: &str) -> u32 {
    ctx.memory.write::<u32>(at.wrapping_sub(4), 0xffff_ffff);
    let mut p = at;
    for u in s.encode_utf16().chain([0]) {
        ctx.memory.write::<u16>(p, u);
        p = p.wrapping_add(2);
    }
    at
}

fn methods() -> impl Iterator<Item = &'static str> {
    [
        IWbemLocator::EXPORTS,
        IWbemServices::EXPORTS,
        IEnumWbemClassObject::EXPORTS,
        IWbemClassObject::EXPORTS,
    ]
    .into_iter()
    .flatten()
    .copied()
}

/// A context with a small process heap, the methods registered and a locator.
fn setup() -> (Context, u32) {
    let mut ctx = context();
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
    for (i, m) in methods().enumerate() {
        crate::kernel32::register_export(DLL, m, 0x100u32.wrapping_add(i as u32));
    }
    ctx.memory.write(RIID, guid_bytes(IID_IWBEMLOCATOR));
    let locator = create(&mut ctx, 0, RIID).unwrap_or(0);
    assert_ne!(locator, 0);
    (ctx, locator)
}

/// ConnectServer's result and the pointer it left, the other arguments NULL.
fn connect(ctx: &mut Context, locator: u32, path: &str) -> (u32, u32) {
    let path = wide(ctx, STR, path);
    ctx.memory.write::<u32>(OUT, SENTINEL);
    let hr = IWbemLocator::ConnectServer(ctx, locator, path, 0, 0, 0, 0, 0, 0, OUT);
    (hr, ctx.memory.read::<u32>(OUT))
}

fn services(ctx: &mut Context, locator: u32) -> u32 {
    let (hr, svc) = connect(ctx, locator, r"\\.\root\CIMV2");
    assert_eq!(hr, 0);
    svc
}

fn enumerate(ctx: &mut Context, svc: u32, class: &str, flags: u32) -> (u32, u32) {
    let class = wide(ctx, STR, class);
    ctx.memory.write::<u32>(OUT, SENTINEL);
    let hr = IWbemServices::CreateInstanceEnum(ctx, svc, class, flags, 0, OUT);
    (hr, ctx.memory.read::<u32>(OUT))
}

/// Next's result and the count it gave, the object slots preset.
fn next(ctx: &mut Context, en: u32, timeout: u32, count: u32) -> (u32, u32) {
    ctx.memory.write::<[u32; 4]>(OBJS, [SENTINEL; 4]);
    ctx.memory.write::<u32>(COUNT, SENTINEL);
    let hr = IEnumWbemClassObject::Next(ctx, en, timeout, count, OBJS, COUNT);
    (hr, ctx.memory.read::<u32>(COUNT))
}

fn first_object(ctx: &mut Context, en: u32) -> u32 {
    assert_eq!(next(ctx, en, 10000, 1), (0, 1));
    ctx.memory.read::<u32>(OBJS)
}

/// Get's result; the VARIANT and the type are preset.
fn get(ctx: &mut Context, obj: u32, name: &str, flags: u32) -> u32 {
    let name = wide(ctx, STR2, name);
    ctx.memory.write::<[u8; 16]>(VAR, [0xcc; 16]);
    ctx.memory.write::<u32>(TYPE, SENTINEL);
    ctx.memory.write::<u32>(FLAVOR, SENTINEL);
    IWbemClassObject::Get(ctx, obj, name, flags, VAR, TYPE, FLAVOR)
}

fn bstr_at(ctx: &Context, p: u32) -> String {
    let n = ctx.memory.read::<u32>(p.wrapping_sub(4)) / 2;
    let at = |i: u32| ctx.memory.read::<u16>(p.wrapping_add(i.wrapping_mul(2)));
    let units: Vec<u16> = (0..n).map(at).collect();
    assert_eq!(at(n), 0, "terminator");
    String::from_utf16_lossy(&units)
}

/// The method in slot `slot` of the object's table.
fn slot(ctx: &Context, obj: u32, slot: u32) -> u32 {
    let table = ctx.memory.read::<u32>(obj);
    ctx.memory
        .read::<u32>(table.wrapping_add(slot.wrapping_mul(4)))
}

fn address(method: &str) -> u32 {
    crate::hooks::lookup_export(DLL, method).unwrap_or(0)
}

/// include/wbemcli.idl: every method of the four interfaces has its slot, in the header's order.
#[test]
fn every_slot() {
    assert_eq!(IWbemLocator::VTABLE_ENTRIES.len(), 4);
    assert_eq!(IWbemServices::VTABLE_ENTRIES.len(), 26);
    assert_eq!(IEnumWbemClassObject::VTABLE_ENTRIES.len(), 8);
    assert_eq!(IWbemClassObject::VTABLE_ENTRIES.len(), 27);
    assert_eq!(IWbemLocator::VTABLE_ENTRIES.get(3), Some(&"ConnectServer"));
    assert_eq!(IWbemServices::VTABLE_ENTRIES.get(3), Some(&"OpenNamespace"));
    assert_eq!(
        IWbemServices::VTABLE_ENTRIES.get(0x48 / 4),
        Some(&"CreateInstanceEnum")
    );
    assert_eq!(
        IWbemServices::VTABLE_ENTRIES.get(25),
        Some(&"ExecMethodAsync")
    );
    assert_eq!(
        IEnumWbemClassObject::VTABLE_ENTRIES.get(3..),
        Some(&["Reset", "Next", "NextAsync", "Clone", "Skip"][..])
    );
    assert_eq!(IWbemClassObject::VTABLE_ENTRIES.get(0x10 / 4), Some(&"Get"));
    assert_eq!(
        IWbemClassObject::VTABLE_ENTRIES.get(26),
        Some(&"GetMethodOrigin")
    );
}

/// A method not implemented here answers WBEM_E_NOT_SUPPORTED and is listed as a refusing stub,
/// so that a call logs it by name (the dllexport wrapper's faked line).
#[test]
fn other_methods_refuse() {
    let implemented = [
        "QueryInterface",
        "AddRef",
        "Release",
        "ConnectServer",
        "CreateInstanceEnum",
        "Reset",
        "Next",
        "Clone",
        "Get",
    ];
    let mut refused: usize = 0;
    for full in methods() {
        let (iface, method) = full.split_once("::").unwrap_or_default();
        // IWbemClassObject::Next, BeginEnumeration and Clone are other methods than the
        // enumerator's.
        let done = implemented.contains(&method)
            && !(iface == "IWbemClassObject" && matches!(method, "Next" | "Clone"));
        let want = if done {
            crate::stub_kind::NONE
        } else {
            crate::stub_kind::IGNORES_FAILS
        };
        assert_eq!(
            crate::export_kind(&format!("{DLL}::{full}")),
            Some(want),
            "{full}"
        );
        refused = refused.saturating_add(usize::from(!done));
    }
    assert_eq!(refused, 22 + 2 + 23);
    let mut ctx = context();
    assert_eq!(
        IWbemServices::ExecQuery(&mut ctx, 0, 0, 0, 0, 0, 0),
        WBEM_E_NOT_SUPPORTED
    );
    assert_eq!(
        IEnumWbemClassObject::Skip(&mut ctx, 0, 0, 0),
        WBEM_E_NOT_SUPPORTED
    );
}

/// The calls Prey makes (read in prey.exe), with its arguments, each method found in the
/// object's table where Prey looks for it.
#[test]
fn prey_chain() {
    in_own_process(concat!(module_path!(), "::prey_chain"), || {
        let (mut ctx, locator) = setup();
        assert_eq!(
            slot(&ctx, locator, 3),
            address("IWbemLocator::ConnectServer")
        );
        let svc = services(&mut ctx, locator);
        assert_eq!(
            crate::ole32::CoSetProxyBlanket(&mut ctx, svc, 10, 0, 0, 3, 3, 0, 0),
            0
        );
        assert_eq!(
            slot(&ctx, svc, 0x48 / 4),
            address("IWbemServices::CreateInstanceEnum")
        );
        let (hr, en) = enumerate(&mut ctx, svc, "Win32_VideoController", 1);
        assert_eq!(hr, 0);
        assert_eq!(slot(&ctx, en, 4), address("IEnumWbemClassObject::Next"));
        let obj = first_object(&mut ctx, en);
        assert_eq!(slot(&ctx, obj, 0x10 / 4), address("IWbemClassObject::Get"));
        let name = wide(&mut ctx, STR2, "AdapterRAM");
        ctx.memory.write::<[u8; 16]>(VAR, [0; 16]);
        assert_eq!(IWbemClassObject::Get(&mut ctx, obj, name, 0, VAR, 0, 0), 0);
        // "Numbers" (WMI): a uint32 property is VT_I4. Prey reads it signed.
        assert_eq!(ctx.memory.read::<u16>(VAR), 3);
        let ram = ctx.memory.read::<i32>(VAR + 8);
        assert_eq!(ram as u32, adapter_ram(crate::cpu_info::video_memory()));
        assert!(ram >= 0);
        // services.c:58-67: the last Release gives 0.
        assert_eq!(IWbemClassObject::Release(&mut ctx, obj), 0);
        assert_eq!(IEnumWbemClassObject::Release(&mut ctx, en), 0);
        assert_eq!(IWbemServices::Release(&mut ctx, svc), 0);
        assert_eq!(IWbemLocator::Release(&mut ctx, locator), 0);
    });
}

/// AdapterRAM follows the program's year: 1024 MB for one of 1 January 2009.
#[test]
fn adapter_ram_of_a_2009_program() {
    in_own_process(
        concat!(module_path!(), "::adapter_ram_of_a_2009_program"),
        || {
            let (mut ctx, locator) = setup();
            crate::cpu_info::tests_program_year::set_program(1_230_768_000);
            let svc = services(&mut ctx, locator);
            let (_, en) = enumerate(&mut ctx, svc, "Win32_VideoController", 1);
            let obj = first_object(&mut ctx, en);
            assert_eq!(get(&mut ctx, obj, "AdapterRAM", 0), 0);
            assert_eq!(ctx.memory.read::<[u32; 4]>(VAR), [3, 0, 1024 << 20, 0]);
        },
    );
}

/// The whole chain many times over in a 24 KB heap: the last Release frees each object. The
/// string is the program's to free (as its VariantClear does).
#[test]
fn objects_are_freed() {
    in_own_process(concat!(module_path!(), "::objects_are_freed"), || {
        let (mut ctx, locator) = setup();
        for _ in 0..3000 {
            let svc = services(&mut ctx, locator);
            let (hr, en) = enumerate(&mut ctx, svc, "Win32_VideoController", 1);
            assert_eq!(hr, 0);
            let obj = first_object(&mut ctx, en);
            assert_eq!(get(&mut ctx, obj, "Name", 0), 0);
            let bstr = ctx.memory.read::<u32>(VAR + 8);
            crate::kernel32::lock()
                .process_heap
                .free(&mut ctx.memory, bstr.wrapping_sub(4));
            // Released in the order they were made: none needs its maker.
            assert_eq!(IWbemServices::Release(&mut ctx, svc), 0);
            assert_eq!(IEnumWbemClassObject::Release(&mut ctx, en), 0);
            assert_eq!(IWbemClassObject::Release(&mut ctx, obj), 0);
        }
    });
}

/// ConnectServer's namespace. services.c:106-132 is Wine's table of paths; the rows here are
/// those whose result doesn't depend on a namespace this implementation doesn't have (only
/// root\CIMV2). Its success rows are followed by \CIMV2.
#[test]
fn connect_server_paths() {
    in_own_process(concat!(module_path!(), "::connect_server_paths"), || {
        let (mut ctx, locator) = setup();
        let good = [
            r"\\.\root\CIMV2",         // Prey's
            r"ROOT\CIMV2",             // services.c:124
            r"ROOT/CIMV2",             // services.c:127
            r"root\cimv2",             // any case
            r"\/.\ROOT\CIMV2",         // services.c:117's prefix
            r"//.\ROOT\CIMV2",         // :118
            r"\\./ROOT\CIMV2",         // :119
            r"//./ROOT/CIMV2",         // :120
            r"\\localhost\ROOT\CIMV2", // :131
            r"\\LOCALHOST\ROOT\CIMV2", // :132
        ];
        for path in good {
            let (hr, svc) = connect(&mut ctx, locator, path);
            assert_eq!(hr, 0, "{path}");
            assert_ne!(svc, 0, "{path}");
            assert_eq!(IWbemServices::Release(&mut ctx, svc), 0);
        }
        // The NULL pointer is Microsoft's page (ConnectServer); the recording (wbemprox_chain.c)
        // leaves it untouched.
        let bad = [
            ("", WBEM_E_INVALID_NAMESPACE),             // :106
            (r"\", WBEM_E_INVALID_NAMESPACE),           // :107
            (r"\\", WBEM_E_INVALID_NAMESPACE),          // :108
            (r"\\.", WBEM_E_INVALID_NAMESPACE),         // :109
            (r"\\.\", WBEM_E_INVALID_NAMESPACE),        // :110
            (r"\ROOT", WBEM_E_INVALID_NAMESPACE),       // :111
            (r"\\ROOT", SERVER_UNAVAILABLE),            // :112
            (r"\\.ROOT", SERVER_UNAVAILABLE),           // :113
            (r"\\.\NONE", WBEM_E_INVALID_NAMESPACE),    // :114
            (r"\\\.\ROOT", WBEM_E_INVALID_PARAMETER),   // :116
            ("NONE", WBEM_E_INVALID_NAMESPACE),         // :121
            (r"ROOT\NONE", WBEM_E_INVALID_NAMESPACE),   // :123
            (r"ROOT\\CIMV2", WBEM_E_INVALID_NAMESPACE), // :125
            (r"ROOT\CIMV2\", WBEM_E_INVALID_NAMESPACE), // :126
            (r"root\cimv0", WBEM_E_INVALID_NAMESPACE),  // :129
            (r"root\cimv1", WBEM_E_INVALID_NAMESPACE),  // :130
        ];
        for (path, want) in bad {
            assert_eq!(connect(&mut ctx, locator, path), (want, 0), "{path}");
        }
        // Differences: Windows has these two namespaces (services.c:122, :128: S_OK).
        for path in ["ROOT", r"root\default"] {
            assert_eq!(
                connect(&mut ctx, locator, path),
                (WBEM_E_INVALID_NAMESPACE, 0),
                "{path}"
            );
        }
    });
}

#[test]
fn connect_server_arguments() {
    in_own_process(
        concat!(module_path!(), "::connect_server_arguments"),
        || {
            let (mut ctx, locator) = setup();
            ctx.memory.write::<u32>(OUT, SENTINEL);
            // probe: "ConnectServer NULL" (the code). The NULL pointer is Microsoft's page; the
            // recording leaves it untouched.
            assert_eq!(
                IWbemLocator::ConnectServer(&mut ctx, locator, 0, 0, 0, 0, 0, 0, 0, OUT),
                WBEM_E_INVALID_PARAMETER
            );
            assert_eq!(ctx.memory.read::<u32>(OUT), 0);
            let path = wide(&mut ctx, STR, r"root\cimv2");
            // our choice: Wine faults
            assert_eq!(
                IWbemLocator::ConnectServer(&mut ctx, locator, path, 0, 0, 0, 0, 0, 0, 0),
                WBEM_E_INVALID_PARAMETER
            );
            // "WMI Error Constants", WBEM_E_LOCAL_CREDENTIALS: "User specified a
            // username/password/authority on a local connection." The recording (wbemprox_chain.c,
            // "ConnectServer local with user and password") gives S_OK; this follows Microsoft.
            let word = wide(&mut ctx, STR2, "somebody");
            for (user, password, authority) in [(word, 0, 0), (0, word, 0), (0, 0, word)] {
                ctx.memory.write::<u32>(OUT, SENTINEL);
                assert_eq!(
                    IWbemLocator::ConnectServer(
                        &mut ctx, locator, path, user, password, 0, 0, authority, 0, OUT
                    ),
                    WBEM_E_LOCAL_CREDENTIALS
                );
                assert_eq!(ctx.memory.read::<u32>(OUT), 0);
            }
        },
    );
}

#[test]
fn create_instance_enum_arguments() {
    in_own_process(
        concat!(module_path!(), "::create_instance_enum_arguments"),
        || {
            let (mut ctx, locator) = setup();
            let svc = services(&mut ctx, locator);
            // WMI class names don't depend on case.
            // probe: "CreateInstanceEnum lower case"
            let (hr, en) = enumerate(&mut ctx, svc, "win32_videocontroller", 1);
            assert_eq!(hr, 0);
            assert_eq!(IEnumWbemClassObject::Release(&mut ctx, en), 0);
            // Microsoft's page lists WBEM_E_INVALID_CLASS (Wine: S_OK and an empty enumerator).
            assert_eq!(
                enumerate(&mut ctx, svc, "Win32_NoSuchClass", 1),
                (WBEM_E_INVALID_CLASS, 0)
            );
            // Microsoft, CreateInstanceEnum: strFilter can't be NULL (Wine faults). The NULL
            // pointer expected is our choice.
            ctx.memory.write::<u32>(OUT, SENTINEL);
            assert_eq!(
                IWbemServices::CreateInstanceEnum(&mut ctx, svc, 0, 1, 0, OUT),
                WBEM_E_INVALID_PARAMETER
            );
            assert_eq!(ctx.memory.read::<u32>(OUT), 0);
            // our choice: Wine faults
            let class = wide(&mut ctx, STR, "Win32_VideoController");
            assert_eq!(
                IWbemServices::CreateInstanceEnum(&mut ctx, svc, class, 1, 0, 0),
                WBEM_E_INVALID_PARAMETER
            );
        },
    );
}

/// query.c:318-361 (test_IEnumWbemClassObject_Next), with the one instance for its
/// num_objects, and Microsoft's IEnumWbemClassObject::Next: WBEM_S_FALSE when fewer objects
/// than asked for were left.
#[test]
fn next_and_reset() {
    in_own_process(concat!(module_path!(), "::next_and_reset"), || {
        let (mut ctx, locator) = setup();
        let svc = services(&mut ctx, locator);
        let (_, en) = enumerate(&mut ctx, svc, "Win32_VideoController", 1);
        ctx.memory.write::<u32>(COUNT, 2);
        assert_eq!(
            IEnumWbemClassObject::Next(&mut ctx, en, 10000, 1, 0, COUNT),
            WBEM_E_INVALID_PARAMETER
        );
        assert_eq!(ctx.memory.read::<u32>(COUNT), 2);
        assert_eq!(
            IEnumWbemClassObject::Next(&mut ctx, en, 10000, 1, OBJS, 0),
            WBEM_E_INVALID_PARAMETER
        );
        assert_eq!(next(&mut ctx, en, 10000, 0), (0, 0));
        let obj = first_object(&mut ctx, en);
        assert_eq!(IWbemClassObject::Release(&mut ctx, obj), 0);
        assert_eq!(next(&mut ctx, en, 10000, 1), (WBEM_S_FALSE, 0));
        assert_eq!(next(&mut ctx, en, 0, 1), (WBEM_S_FALSE, 0));
        assert_eq!(ctx.memory.read::<u32>(OBJS), SENTINEL);
        // More than there are: the one, and WBEM_S_FALSE, with either extreme timeout.
        for timeout in [0, INFINITE] {
            assert_eq!(IEnumWbemClassObject::Reset(&mut ctx, en), 0);
            assert_eq!(next(&mut ctx, en, timeout, 0x4000_0000), (WBEM_S_FALSE, 1));
            let objs = ctx.memory.read::<[u32; 2]>(OBJS);
            assert_eq!(objs[1], SENTINEL);
            assert_eq!(IWbemClassObject::Release(&mut ctx, objs[0]), 0);
        }
    });
}

/// Microsoft, IEnumWbemClassObject::Clone: a copy "retaining its current position"; with
/// WBEM_FLAG_FORWARD_ONLY neither Clone nor Reset works (their pages; the codes are not
/// given).
#[test]
fn clone_and_forward_only() {
    in_own_process(concat!(module_path!(), "::clone_and_forward_only"), || {
        let (mut ctx, locator) = setup();
        let svc = services(&mut ctx, locator);
        let (_, en) = enumerate(&mut ctx, svc, "Win32_VideoController", 1);
        let clone = |ctx: &mut Context, en: u32| {
            ctx.memory.write::<u32>(OUT, SENTINEL);
            let hr = IEnumWbemClassObject::Clone(ctx, en, OUT);
            (hr, ctx.memory.read::<u32>(OUT))
        };
        let (hr, at_start) = clone(&mut ctx, en);
        assert_eq!(hr, 0);
        let obj = first_object(&mut ctx, en);
        assert_eq!(IWbemClassObject::Release(&mut ctx, obj), 0);
        let (hr, at_end) = clone(&mut ctx, en);
        assert_eq!(hr, 0);
        // The clone made at the start still has the instance, the one made at the end none.
        assert_eq!(next(&mut ctx, at_start, 10000, 1), (0, 1));
        let obj = ctx.memory.read::<u32>(OBJS);
        assert_eq!(IWbemClassObject::Release(&mut ctx, obj), 0);
        assert_eq!(next(&mut ctx, at_end, 10000, 1), (WBEM_S_FALSE, 0));
        // our choice: Wine faults
        assert_eq!(
            IEnumWbemClassObject::Clone(&mut ctx, en, 0),
            WBEM_E_INVALID_PARAMETER
        );
        let (_, forward) = enumerate(&mut ctx, svc, "Win32_VideoController", FORWARD_ONLY);
        let obj = first_object(&mut ctx, forward);
        assert_eq!(IWbemClassObject::Release(&mut ctx, obj), 0);
        assert!((IEnumWbemClassObject::Reset(&mut ctx, forward) as i32) < 0);
        assert_eq!(next(&mut ctx, forward, 10000, 1), (WBEM_S_FALSE, 0));
        let (hr, none) = clone(&mut ctx, forward);
        assert!((hr as i32) < 0);
        assert_eq!(none, 0);
    });
}

/// Get. The types: Microsoft's Win32_VideoController (AdapterRAM uint32, the others string),
/// "Numbers" (uint32 is VT_I4; query.c:483 the same) and include/wbemcli.idl (CIM types). The
/// values are our Direct3D adapter's.
#[test]
fn get_properties() {
    in_own_process(concat!(module_path!(), "::get_properties"), || {
        let (mut ctx, locator) = setup();
        let svc = services(&mut ctx, locator);
        let (_, en) = enumerate(&mut ctx, svc, "Win32_VideoController", 1);
        let obj = first_object(&mut ctx, en);

        for name in ["AdapterRAM", "adapterram"] {
            assert_eq!(get(&mut ctx, obj, name, 0), 0, "{name}");
            // The whole VARIANT is written, its reserved words and unused bytes zero.
            assert_eq!(
                ctx.memory.read::<[u32; 4]>(VAR),
                [3, 0, adapter_ram(crate::cpu_info::video_memory()), 0]
            );
            assert_eq!(ctx.memory.read::<u32>(TYPE), CIM_UINT32);
            // probe: "Get AdapterRAM" (flavor)
            assert_eq!(ctx.memory.read::<u32>(FLAVOR), 0);
        }

        // D3DADAPTER_IDENTIFIER9: Driver[512], then Description[512].
        let id = 0x5000;
        assert_eq!(
            crate::d3d9::IDirect3D9::GetAdapterIdentifier(&mut ctx, 0, 0, 0, id),
            0
        );
        let adapter: String = ctx
            .memory
            .read_cstr(id + 512)
            .iter()
            .map(|&c| c as char)
            .collect();
        for name in ["Name", "Description"] {
            assert_eq!(get(&mut ctx, obj, name, 0), 0, "{name}");
            assert_eq!(ctx.memory.read::<u16>(VAR), 8, "{name}");
            let p = ctx.memory.read::<u32>(VAR + 8);
            assert_eq!(bstr_at(&ctx, p), adapter, "{name}");
            assert_eq!(ctx.memory.read::<u32>(TYPE), CIM_STRING);
        }
        // probe: "Get DeviceID"
        assert_eq!(get(&mut ctx, obj, "DeviceID", 0), 0);
        let p = ctx.memory.read::<u32>(VAR + 8);
        assert_eq!(bstr_at(&ctx, p), "VideoController1");

        // query.c:1004: a property the class object doesn't have. Microsoft, Get: pVal isn't
        // modified on an error.
        assert_eq!(get(&mut ctx, obj, "NoSuchProperty", 0), WBEM_E_NOT_FOUND);
        assert_eq!(ctx.memory.read::<[u8; 16]>(VAR), [0xcc; 16]);
        // Microsoft, Get: lFlags must be 0 (Wine ignores it).
        assert_eq!(
            get(&mut ctx, obj, "AdapterRAM", 1),
            WBEM_E_INVALID_PARAMETER
        );
        assert_eq!(ctx.memory.read::<[u8; 16]>(VAR), [0xcc; 16]);
        // Without a VARIANT: S_OK, and the type is told (wbemprox_review1.c, "Get AdapterRAM,
        // no VARIANT": 0x13; "Get Name, no VARIANT": 0x8). The string isn't leaked.
        let name = wide(&mut ctx, STR2, "AdapterRAM");
        assert_eq!(IWbemClassObject::Get(&mut ctx, obj, name, 0, 0, 0, 0), 0);
        let text = wide(&mut ctx, STR2, "Name");
        for _ in 0..3000 {
            ctx.memory.write::<u32>(TYPE, SENTINEL);
            assert_eq!(IWbemClassObject::Get(&mut ctx, obj, text, 0, 0, TYPE, 0), 0);
            assert_eq!(ctx.memory.read::<u32>(TYPE), CIM_STRING);
        }
        // Our choice (Wine faults): no name.
        assert_eq!(
            IWbemClassObject::Get(&mut ctx, obj, 0, 0, VAR, 0, 0),
            WBEM_E_INVALID_PARAMETER
        );
    });
}

/// Win32_VideoController.AdapterRAM is 32 bits, and Prey reads it signed: a figure of 2 GB or
/// more is limited below it, not cut off.
#[test]
fn adapter_ram_limit() {
    assert_eq!(adapter_ram(0), 0);
    assert_eq!(adapter_ram(0x1000_0000), 0x1000_0000);
    assert_eq!(adapter_ram(0x7fff_ffff), 0x7fff_ffff);
    assert_eq!(adapter_ram(0x8000_0000), 0x7fff_ffff);
    assert_eq!(adapter_ram(0xffff_ffff), 0x7fff_ffff);
}

/// IUnknown of the four objects (Microsoft, IUnknown::QueryInterface: E_NOINTERFACE and NULL for
/// an interface the object hasn't, E_POINTER for no place to put it).
#[test]
fn iunknown() {
    in_own_process(concat!(module_path!(), "::iunknown"), || {
        let (mut ctx, locator) = setup();
        let svc = services(&mut ctx, locator);
        let (_, en) = enumerate(&mut ctx, svc, "Win32_VideoController", 1);
        let obj = first_object(&mut ctx, en);
        type Query = fn(&mut Context, u32, u32, u32) -> u32;
        type Count = fn(&mut Context, u32) -> u32;
        let rows: [(u32, u128, Query, Count, Count); 4] = [
            (
                locator,
                IID_IWBEMLOCATOR,
                IWbemLocator::QueryInterface,
                IWbemLocator::AddRef,
                IWbemLocator::Release,
            ),
            (
                svc,
                IID_IWBEMSERVICES,
                IWbemServices::QueryInterface,
                IWbemServices::AddRef,
                IWbemServices::Release,
            ),
            (
                en,
                IID_IENUMWBEMCLASSOBJECT,
                IEnumWbemClassObject::QueryInterface,
                IEnumWbemClassObject::AddRef,
                IEnumWbemClassObject::Release,
            ),
            (
                obj,
                IID_IWBEMCLASSOBJECT,
                IWbemClassObject::QueryInterface,
                IWbemClassObject::AddRef,
                IWbemClassObject::Release,
            ),
        ];
        for (this, iid, query, add_ref, release) in rows {
            for good in [IID_IUNKNOWN, iid] {
                ctx.memory.write(RIID, guid_bytes(good));
                ctx.memory.write::<u32>(OUT, SENTINEL);
                assert_eq!(query(&mut ctx, this, RIID, OUT), 0);
                assert_eq!(ctx.memory.read::<u32>(OUT), this);
                assert_eq!(release(&mut ctx, this), 1);
            }
            // The NULL for a refused interface is Microsoft's page; the recording ("QueryInterface
            // bogus") leaves it untouched.
            // IClientSecurity: a difference (services.c:75: S_OK on the services object).
            ctx.memory
                .write(RIID, guid_bytes(0x0000013d_0000_0000_c000_000000000046));
            ctx.memory.write::<u32>(OUT, SENTINEL);
            assert_eq!(query(&mut ctx, this, RIID, OUT), 0x8000_4002);
            assert_eq!(ctx.memory.read::<u32>(OUT), 0);
            assert_eq!(query(&mut ctx, this, RIID, 0), 0x8000_4003);
            assert_eq!(add_ref(&mut ctx, this), 2);
            assert_eq!(release(&mut ctx, this), 1);
            assert_eq!(release(&mut ctx, this), 0);
        }
    });
}

/// CoCreateInstance's side: the interfaces the class gives, and no aggregation (Microsoft,
/// CoCreateInstance: CLASS_E_NOAGGREGATION).
#[test]
fn class_creation() {
    in_own_process(concat!(module_path!(), "::class_creation"), || {
        let (mut ctx, locator) = setup();
        ctx.memory.write(RIID, guid_bytes(IID_IUNKNOWN));
        let second = create(&mut ctx, 0, RIID).unwrap_or(0);
        assert_ne!(second, 0);
        assert_ne!(second, locator);
        assert_eq!(create(&mut ctx, second, RIID), Err(0x8004_0110));
        ctx.memory.write(RIID, guid_bytes(IID_IWBEMSERVICES));
        assert_eq!(create(&mut ctx, 0, RIID), Err(0x8000_4002));
    });
}
