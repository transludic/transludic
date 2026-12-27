//! CoGetClassObject and CoCreateInstance reaching a translated in-process server (ole32_inproc.rs):
//! the class's InprocServer32 from THESEUS_REGISTRY, the module's DllGetClassObject, the factory's
//! CreateInstance and Release, and Wine's errors (combase.c com_get_class_object,
//! CoCreateInstanceEx; apartment.c apartment_add_dll).

use crate::test_util::{CALLBACK_1, CALLBACK_3, CALLBACK_4, ON_CALLBACK, context, in_own_process};
use runtime::{Context, ModuleData};

const REGDB_E_CLASSNOTREG: u32 = 0x8004_0154;
const E_ACCESSDENIED: u32 = 0x8007_0005;
const CO_E_DLLNOTFOUND: u32 = 0x8004_01f8;
const E_NOINTERFACE: u32 = 0x8000_4002;

/// CLSID {11223344-5566-7788-99AA-BBCCDDEEFF00} (the server's), and one of a DLL the program
/// lacks, and one with a server without DllGetClassObject; IID_IClassFactory's bytes.
const CLSID: [u8; 16] = [
    0x44, 0x33, 0x22, 0x11, 0x66, 0x55, 0x88, 0x77, 0x99, 0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff, 0x00,
];
const CLSID_ELSEWHERE: [u8; 16] = [0x01; 16];
const CLSID_NO_EXPORT: [u8; 16] = [0x02; 16];
const CLSID_UNREGISTERED: [u8; 16] = [0x03; 16];
const CLSID_QUOTED: [u8; 16] = [0x04; 16];
const E_UNEXPECTED: u32 = 0x8000_ffff;
const S_FALSE: u32 = 1;
const IID_ICLASSFACTORY: [u8; 16] = [0x01, 0, 0, 0, 0, 0, 0, 0, 0xc0, 0, 0, 0, 0, 0, 0, 0x46];

// Guest data (above the test callbacks' addresses, below the stack and the heap).
const RCLSID: u32 = 0x4000;
const RIID: u32 = 0x4010;
const PPV: u32 = 0x4020;
const FACTORY: u32 = 0x4100;
const VTABLE: u32 = 0x4110;
const OBJ: u32 = 0x4200;

static SERVER: ModuleData = ModuleData {
    name: "server.dll",
    path: "C:\\Game\\server.dll",
    base: 0xa000,
    size: 0x1000,
    entry: 0,
    is_dll: true,
    exports: &[("DllGetClassObject", CALLBACK_3)],
    ordinals: &[],
    imports: &[],
    resources: 0..0,
    funcs: runtime::CodeMap::EMPTY,
    init: |_, _, _| {},
};
static NO_EXPORT: ModuleData = ModuleData {
    name: "plain.dll",
    path: "C:\\Game\\plain.dll",
    base: 0xb000,
    size: 0x1000,
    entry: 0,
    is_dll: true,
    exports: &[],
    ordinals: &[],
    imports: &[],
    resources: 0..0,
    funcs: runtime::CodeMap::EMPTY,
    init: |_, _, _| {},
};

fn key(g: &[u8; 16]) -> String {
    let mut ctx = context();
    ctx.memory.write(RCLSID, *g);
    crate::ole32_inproc::clsid_key(&ctx, RCLSID)
}

/// A process with the two modules, a registry naming their classes, and a factory at FACTORY
/// whose CreateInstance answers `create_hr`. Returns the context and the calls the guest
/// functions got: (callback address, arguments).
type Calls = std::rc::Rc<std::cell::RefCell<Vec<(u32, [u32; 5])>>>;

fn setup(create_hr: u32) -> (Context, Calls) {
    setup_with(create_hr, FACTORY)
}

/// `setup`, with DllGetClassObject handing back `factory`.
fn setup_with(
    create_hr: u32,
    factory: u32,
) -> (
    Context,
    std::rc::Rc<std::cell::RefCell<Vec<(u32, [u32; 5])>>>,
) {
    let reg = std::env::temp_dir().join(format!("ole32_inproc_{}.reg", std::process::id()));
    std::fs::write(
        &reg,
        format!(
            "HKCR\\CLSID\\{}\\InprocServer32\t\tsz\tC:\\Game\\server.dll\n\
             HKCR\\CLSID\\{}\\InprocServer32\t\tsz\tC:\\Windows\\system32\\msxml3.dll\n\
             HKCR\\CLSID\\{}\\InprocServer32\t\tsz\tplain.dll\n\
             HKCR\\CLSID\\{}\\InprocServer32\t\tsz\t\"C:\\Game\\server.dll\" /quoted\n",
            key(&CLSID),
            key(&CLSID_ELSEWHERE),
            key(&CLSID_NO_EXPORT),
            key(&CLSID_QUOTED)
        ),
    )
    .unwrap();
    unsafe { std::env::set_var("THESEUS_REGISTRY", &reg) };
    let mut ctx = context();
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
    crate::program::set_modules_for_tests(&[&SERVER, &NO_EXPORT]);
    ctx.memory
        .write(VTABLE, [0u32, 0, CALLBACK_1, CALLBACK_4, 0]);
    ctx.memory.write(FACTORY, VTABLE);
    let calls = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let c = calls.clone();
    ON_CALLBACK.with(|cb| {
        *cb.borrow_mut() = Some(Box::new(move |ctx: &mut Context, addr, args| {
            c.borrow_mut().push((addr, args));
            ctx.cpu.regs.eax = match addr {
                // DllGetClassObject(rclsid, riid, ppv): the factory.
                CALLBACK_3 => {
                    ctx.memory.write::<u32>(args[2], factory);
                    0
                }
                // IClassFactory::CreateInstance(this, outer, riid, ppv).
                CALLBACK_4 => {
                    if create_hr & 0x8000_0000 == 0 {
                        ctx.memory.write::<u32>(args[3], OBJ);
                    }
                    create_hr
                }
                _ => 0, // Release
            };
        }))
    });
    (ctx, calls)
}

fn create(ctx: &mut Context, clsid: [u8; 16]) -> u32 {
    create_in(ctx, clsid, 1)
}

fn create_in(ctx: &mut Context, clsid: [u8; 16], clsctx: u32) -> u32 {
    ctx.memory.write(RCLSID, clsid);
    ctx.memory.write(RIID, [0x55u8; 16]);
    ctx.memory.write::<u32>(PPV, 0xdead_beef);
    crate::ole32::CoCreateInstance(ctx, RCLSID, 0, clsctx, RIID, PPV)
}

#[test]
fn clsid_key_is_the_registry_form() {
    assert_eq!(key(&CLSID), "{11223344-5566-7788-99AA-BBCCDDEEFF00}");
}

/// The registered server's factory makes the object; the factory is released once.
#[test]
fn create_instance_through_dll_get_class_object() {
    in_own_process(
        concat!(
            module_path!(),
            "::create_instance_through_dll_get_class_object"
        ),
        || {
            let (mut ctx, calls) = setup(0);
            assert_eq!(create(&mut ctx, CLSID), 0);
            assert_eq!(ctx.memory.read::<u32>(PPV), OBJ);
            let calls = calls.borrow();
            assert_eq!(calls.len(), 3, "{calls:x?}");
            let (a, get) = calls[0];
            assert_eq!(a, CALLBACK_3);
            assert_eq!(get[0], RCLSID);
            assert_eq!(ctx.memory.read::<[u8; 16]>(get[1]), IID_ICLASSFACTORY);
            assert_eq!(calls[1].0, CALLBACK_4);
            assert_eq!(&calls[1].1[..3], &[FACTORY, 0, RIID]);
            assert_eq!((calls[2].0, calls[2].1[0]), (CALLBACK_1, FACTORY));
        },
    );
}

/// Wine's CoCreateInstanceEx: a failing CreateInstance's HRESULT, *ppv NULL, the factory
/// released all the same.
#[test]
fn create_instance_failure_releases_the_factory() {
    in_own_process(
        concat!(
            module_path!(),
            "::create_instance_failure_releases_the_factory"
        ),
        || {
            let (mut ctx, calls) = setup(E_NOINTERFACE);
            assert_eq!(create(&mut ctx, CLSID), E_NOINTERFACE);
            assert_eq!(ctx.memory.read::<u32>(PPV), 0);
            let addrs: Vec<u32> = calls.borrow().iter().map(|c| c.0).collect();
            assert_eq!(addrs, [CALLBACK_3, CALLBACK_4, CALLBACK_1]);
        },
    );
}

/// Wine's apartment_add_dll: a registered DLL the program doesn't have fails to load
/// (E_ACCESSDENIED); one without DllGetClassObject is CO_E_DLLNOTFOUND; an unregistered class
/// stays REGDB_E_CLASSNOTREG. *ppv is NULL each time, and no guest code runs.
#[test]
fn server_errors() {
    in_own_process(concat!(module_path!(), "::server_errors"), || {
        let (mut ctx, calls) = setup(0);
        assert_eq!(create(&mut ctx, CLSID_ELSEWHERE), E_ACCESSDENIED);
        assert_eq!(ctx.memory.read::<u32>(PPV), 0);
        assert_eq!(create(&mut ctx, CLSID_NO_EXPORT), CO_E_DLLNOTFOUND);
        assert_eq!(ctx.memory.read::<u32>(PPV), 0);
        assert_eq!(create(&mut ctx, CLSID_UNREGISTERED), REGDB_E_CLASSNOTREG);
        assert_eq!(ctx.memory.read::<u32>(PPV), 0);
        assert!(calls.borrow().is_empty());
    });
}

/// CoGetClassObject hands back what DllGetClassObject gives, for the interface asked for.
#[test]
fn get_class_object() {
    in_own_process(concat!(module_path!(), "::get_class_object"), || {
        let (mut ctx, calls) = setup(0);
        ctx.memory.write(RCLSID, CLSID);
        ctx.memory.write(RIID, IID_ICLASSFACTORY);
        assert_eq!(
            crate::ole32::CoGetClassObject(&mut ctx, RCLSID, 1, 0, RIID, PPV),
            0
        );
        assert_eq!(ctx.memory.read::<u32>(PPV), FACTORY);
        assert_eq!(calls.borrow()[0].1[..3], [RCLSID, RIID, PPV]);
        ctx.memory.write(RCLSID, CLSID_UNREGISTERED);
        assert_eq!(
            crate::ole32::CoGetClassObject(&mut ctx, RCLSID, 1, 0, RIID, PPV),
            REGDB_E_CLASSNOTREG
        );
        assert_eq!(ctx.memory.read::<u32>(PPV), 0);
    });
}

/// Wine's com_get_class_object reads InprocServer32 only with CLSCTX_INPROC_SERVER: a
/// local-server-only request for a registered class is REGDB_E_CLASSNOTREG, and no guest runs.
#[test]
fn inproc_server_context_only() {
    in_own_process(
        concat!(module_path!(), "::inproc_server_context_only"),
        || {
            let (mut ctx, calls) = setup(0);
            assert_eq!(create_in(&mut ctx, CLSID, 0x4), REGDB_E_CLASSNOTREG);
            assert_eq!(ctx.memory.read::<u32>(PPV), 0);
            assert!(calls.borrow().is_empty());
            assert_eq!(create_in(&mut ctx, CLSID, 0x17), 0); // CLSCTX_ALL
            assert_eq!(ctx.memory.read::<u32>(PPV), OBJ);
        },
    );
}

/// SUCCEEDED, not == S_OK (Wine's FAILED checks): S_FALSE from CreateInstance hands back the
/// object with that code.
#[test]
fn s_false_is_success() {
    in_own_process(concat!(module_path!(), "::s_false_is_success"), || {
        let (mut ctx, _calls) = setup(S_FALSE);
        assert_eq!(create(&mut ctx, CLSID), S_FALSE);
        assert_eq!(ctx.memory.read::<u32>(PPV), OBJ);
    });
}

/// A server that succeeds without a factory: E_UNEXPECTED and *ppv NULL, nothing called on it.
#[test]
fn null_factory() {
    in_own_process(concat!(module_path!(), "::null_factory"), || {
        let (mut ctx, calls) = setup_with(0, 0);
        assert_eq!(create(&mut ctx, CLSID), E_UNEXPECTED);
        assert_eq!(ctx.memory.read::<u32>(PPV), 0);
        assert_eq!(calls.borrow().len(), 1);
    });
}

/// Wine's get_object_dll_path: a quoted InprocServer32 path is the text between the quotes.
#[test]
fn quoted_server_path() {
    in_own_process(concat!(module_path!(), "::quoted_server_path"), || {
        let (mut ctx, _calls) = setup(0);
        assert_eq!(create(&mut ctx, CLSID_QUOTED), 0);
        assert_eq!(ctx.memory.read::<u32>(PPV), OBJ);
    });
}
