//! CLSIDFromString and OleRun, with expected values ported from Wine's conformance tests:
//! dlls/ole32/tests/compobj.c test_CLSIDFromString (its strings and the partial results it
//! observes on Windows) and dlls/ole32/tests/ole2.c test_OleRun (an object without
//! IRunnableObject: S_OK; one whose Run returns 0xdeadc0de: that), and test_CLSIDFromProgID's
//! CLSIDFromString("StdFont") with StdFont registered (here by the test, in the registry).

use super::*;
use crate::test_util::{CALLBACK_1, CALLBACK_2, CALLBACK_3, ON_CALLBACK, context, in_own_process};

const CLSID_STDFONT: [u8; 16] = [
    0x03, 0x52, 0xe3, 0x0b, 0x91, 0x8f, 0xce, 0x11, 0x9d, 0xe3, 0x00, 0xaa, 0x00, 0x4b, 0xb8, 0x51,
];
const STDFONT: &str = "{0be35203-8f91-11ce-9de3-00aa004bb851}";
const STR: u32 = 0x2000;
const OUT: u32 = 0x2200;

fn put_w(ctx: &mut Context, at: u32, s: &[u16]) {
    for (i, c) in s.iter().chain(&[0]).enumerate() {
        ctx.memory.write::<u16>(at + 2 * i as u32, *c);
    }
}

fn clsid(ctx: &mut Context, s: Option<&[u16]>, fill: u8) -> (u32, [u8; 16]) {
    ctx.memory.write::<[u8; 16]>(OUT, [fill; 16]);
    let hr = match s {
        Some(s) => {
            put_w(ctx, STR, s);
            CLSIDFromString(ctx, STR, OUT)
        }
        None => CLSIDFromString(ctx, 0, OUT),
    };
    (hr, ctx.memory.read::<[u8; 16]>(OUT))
}

#[test]
fn clsid_from_string_as_wine() {
    let mut ctx = context();
    let ctx = &mut ctx;
    let stdfont: Vec<u16> = STDFONT.encode_utf16().collect();
    assert_eq!(clsid(ctx, Some(&stdfont), 0), (0, CLSID_STDFONT));
    assert_eq!(clsid(ctx, None, 0xab), (0, [0; 16]));
    assert_eq!(CLSIDFromString(ctx, STR, 0), 0x8007_0057);

    // A valid CLSID with more after it: CO_E_CLASSSTRING, the CLSID parsed.
    let cf: Vec<u16> = "{00000001-0000-0000-c000-000000000046}a"
        .encode_utf16()
        .collect();
    let iid_iclassfactory = [1, 0, 0, 0, 0, 0, 0, 0, 0xc0, 0, 0, 0, 0, 0, 0, 0x46];
    assert_eq!(clsid(ctx, Some(&cf), 0), (0x8004_01f3, iid_iclassfactory));

    // wszCLSID_Broken: StdFont's string padded with 'A' to 49 characters.
    let mut broken = stdfont.clone();
    broken.resize(49, u16::from(b'A'));
    assert_eq!(clsid(ctx, Some(&broken), 0), (0x8004_01f3, CLSID_STDFONT));
    let n = stdfont.len();
    broken[n - 1] = u16::from(b'A');
    assert_eq!(clsid(ctx, Some(&broken), 0), (0x8004_01f3, CLSID_STDFONT));
    broken.truncate(n);
    assert_eq!(clsid(ctx, Some(&broken), 0), (0x8004_01f3, CLSID_STDFONT));
    broken.truncate(n - 1);
    assert_eq!(clsid(ctx, Some(&broken), 0), (0x8004_01f3, CLSID_STDFONT));
    // Without the brace: CLSID_NULL.
    assert_eq!(clsid(ctx, Some(&broken[1..]), 0xcc), (0x8004_01f3, [0; 16]));
    // A bad character at 9 (the first dash): Data1 parsed, Data2 untouched.
    broken[9] = u16::from(b'*');
    let (hr, g) = clsid(ctx, Some(&broken), 0xcc);
    assert_eq!(hr, 0x8004_01f3);
    assert_eq!(g[..4], CLSID_STDFONT[..4]);
    assert_eq!(g[4..6], [0xcc, 0xcc]);
    // At 3: Data1 is what the two digits before it make (0xb), Data2 untouched.
    broken[3] = u16::from(b'*');
    let (hr, g) = clsid(ctx, Some(&broken), 0xcc);
    assert_eq!(hr, 0x8004_01f3);
    assert_eq!(g[..6], [0xb, 0, 0, 0, 0xcc, 0xcc]);
    broken.truncate(3);
    let (hr, g) = clsid(ctx, Some(&broken), 0xcc);
    assert_eq!(hr, 0x8004_01f3);
    assert_eq!(g[..6], [0xb, 0, 0, 0, 0xcc, 0xcc]);
}

const OBJ: u32 = 0x3000;
const VTBL: u32 = 0x3100;

/// An object whose QueryInterface (CALLBACK_3) hands out itself for IRunnableObject when
/// `runnable`, else E_NOINTERFACE; Run (CALLBACK_2) returns 0xdeadc0de; Release (CALLBACK_1)
/// is counted. The calls seen, in order.
fn object(ctx: &mut Context, runnable: bool) -> std::rc::Rc<std::cell::RefCell<Vec<u32>>> {
    ctx.memory.write::<u32>(OBJ, VTBL);
    // QueryInterface, AddRef, Release, GetRunningClass, Run, IsRunning, LockRunning.
    let slots = [
        CALLBACK_3, CALLBACK_1, CALLBACK_1, CALLBACK_2, CALLBACK_2, CALLBACK_1, CALLBACK_3,
    ];
    for (i, f) in slots.iter().enumerate() {
        ctx.memory.write::<u32>(VTBL + 4 * i as u32, *f);
    }
    let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let s = seen.clone();
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx, addr, a| {
            s.borrow_mut().push(addr);
            ctx.cpu.regs.eax = match addr {
                CALLBACK_3 => {
                    assert_eq!(a[0], OBJ);
                    assert_eq!(ctx.memory.read::<[u8; 16]>(a[1]), IID_IRUNNABLEOBJECT);
                    ctx.memory
                        .write::<u32>(a[2], if runnable { OBJ } else { 0 });
                    if runnable { 0 } else { 0x8000_4002 }
                }
                CALLBACK_2 => {
                    assert_eq!(a, [OBJ, 0, a[2], a[3], a[4]]);
                    0xdeadc0de
                }
                _ => 0,
            };
        }))
    });
    seen
}

#[test]
fn ole_run_as_wine() {
    in_own_process(concat!(module_path!(), "::ole_run_as_wine"), || {
        let mut ctx = context();
        let esp = ctx.cpu.regs.esp;
        let seen = object(&mut ctx, false);
        assert_eq!(OleRun(&mut ctx, OBJ), 0);
        assert_eq!(*seen.borrow(), [CALLBACK_3]);
        assert_eq!(ctx.cpu.regs.esp, esp);

        let mut ctx = context();
        let seen = object(&mut ctx, true);
        assert_eq!(OleRun(&mut ctx, OBJ), 0xdeadc0de);
        assert_eq!(*seen.borrow(), [CALLBACK_3, CALLBACK_2, CALLBACK_1]);
        assert_eq!(ctx.cpu.regs.esp, esp);
    });
}

/// REG_SZ data as the registry keeps it: UTF-16 with its NUL (what RegSetValueExW stores and
/// registry_string reads).
fn sz(s: &str) -> Vec<u8> {
    s.encode_utf16()
        .chain([0])
        .flat_map(u16::to_le_bytes)
        .collect()
}

/// A ProgID is looked up under HKEY_CLASSES_ROOT\<progid>\CLSID (Wine's compobj.c
/// test_CLSIDFromProgID: CLSIDFromString("StdFont") is S_OK and CLSID_StdFont, with StdFont
/// registered as Wine registers it); an unregistered one is CO_E_CLASSSTRING, zeroed
/// (test_CLSIDFromString's NULL-CLSID result for a string without a brace).
#[test]
fn clsid_from_string_progid_as_wine() {
    in_own_process(
        concat!(module_path!(), "::clsid_from_string_progid_as_wine"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let value = sz(STDFONT);
            assert_eq!(
                crate::advapi32::create_and_set(0x8000_0000, "StdFont\\CLSID", "", 1, value),
                0
            );
            let progid: Vec<u16> = "StdFont".encode_utf16().collect();
            assert_eq!(clsid(ctx, Some(&progid), 0xcc), (0, CLSID_STDFONT));
            let missing: Vec<u16> = "NonExistent".encode_utf16().collect();
            assert_eq!(clsid(ctx, Some(&missing), 0xcc), (0x8004_01f3, [0; 16]));
            // HKEY_CLASSES_ROOT is HKLM\Software\Classes too (Wine: combase.c
            // open_classes_key), where installers register their classes.
            let value = sz(STDFONT);
            assert_eq!(
                crate::advapi32::create_and_set(
                    0x8000_0002,
                    "SOFTWARE\\Classes\\Game.Object\\CLSID",
                    "",
                    1,
                    value
                ),
                0
            );
            let game: Vec<u16> = "Game.Object".encode_utf16().collect();
            assert_eq!(clsid(ctx, Some(&game), 0xcc), (0, CLSID_STDFONT));

            // The merged view's order: HKCU's class over HKLM's (Wine: open_classes_key, the user
            // key first), and a class the program registered through HKCR over HKLM's.
            let other = "{00000000-0000-0000-c000-000000000046}";
            let other_bytes = [0, 0, 0, 0, 0, 0, 0, 0, 0xc0, 0, 0, 0, 0, 0, 0, 0x46];
            for (root, key) in [
                (0x8000_0001u32, "Software\\Classes\\Game.Object\\CLSID"),
                (0x8000_0000, "Game.Object2\\CLSID"),
            ] {
                let value = sz(other);
                assert_eq!(crate::advapi32::create_and_set(root, key, "", 1, value), 0);
            }
            let value = sz(STDFONT);
            assert_eq!(
                crate::advapi32::create_and_set(
                    0x8000_0002,
                    "SOFTWARE\\Classes\\Game.Object2\\CLSID",
                    "",
                    1,
                    value
                ),
                0
            );
            assert_eq!(
                clsid(ctx, Some(&game), 0xcc),
                (0, other_bytes),
                "HKCU over HKLM"
            );
            let game2: Vec<u16> = "Game.Object2".encode_utf16().collect();
            assert_eq!(
                clsid(ctx, Some(&game2), 0xcc),
                (0, other_bytes),
                "HKCR over HKLM"
            );
        },
    );
}

/// Our choices where Windows and Wine have no answer to give: an empty string, or one longer
/// than a registry key name, is CO_E_CLASSSTRING without a lookup (zeroed, as any string
/// without a brace); a string running off the guest memory is CO_E_CLASSSTRING with
/// ERROR_NOACCESS (bad_pointer; Windows faults).
#[test]
fn clsid_from_string_bad_progids_ours() {
    in_own_process(
        concat!(module_path!(), "::clsid_from_string_bad_progids_ours"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            // "\CLSID" under HKCR would be found for an empty ProgID if it were looked up.
            let value = sz(STDFONT);
            crate::advapi32::create_and_set(0x8000_0000, "CLSID", "", 1, value);
            assert_eq!(clsid(ctx, Some(&[]), 0xcc), (0x8004_01f3, [0; 16]));
            let long = vec![u16::from(b'A'); 300];
            assert_eq!(clsid(ctx, Some(&long), 0xcc), (0x8004_01f3, [0; 16]));
            let end = ctx.memory.bytes.len() as u32;
            ctx.memory.write::<u16>(end - 2, u16::from(b'A'));
            crate::kernel32::set_last_error(0);
            assert_eq!(CLSIDFromString(ctx, end - 2, OUT), 0x8004_01f3);
            assert_eq!(crate::kernel32::GetLastError(ctx), 998);
        },
    );
}

/// An object whose QueryInterface slot isn't code (NULL, or an address no code is at): no
/// call is made and OleRun fails (E_INVALIDARG) instead of panicking.
#[test]
fn ole_run_bad_vtable() {
    in_own_process(concat!(module_path!(), "::ole_run_bad_vtable"), || {
        let mut ctx = context();
        let seen = object(&mut ctx, true);
        for slot in [0, 0x1234] {
            ctx.memory.write::<u32>(VTBL, slot);
            assert_eq!(OleRun(&mut ctx, OBJ), 0x8007_0057);
        }
        assert!(seen.borrow().is_empty());
        // A NULL object: E_INVALIDARG (ours; Wine calls through it and faults).
        assert_eq!(OleRun(&mut ctx, 0), 0x8007_0057);
    });
}
