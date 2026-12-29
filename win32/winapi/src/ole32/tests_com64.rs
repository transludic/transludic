//! COM in a 64-bit program (ticket 3605). Microsoft's x64 ABI and the mingw-w64 x64 headers
//! (objbase.h, unknwn.h): an interface pointer points at an 8-byte pointer to a table of
//! 8-byte method addresses; CoCreateInstance's *ppv is 8 bytes, NULL on failure (Microsoft's
//! page of CoCreateInstance).

use runtime::Context;

use crate::{
    ole32::{CoCreateInstance_win64, CoInitializeEx_win64, CoRegisterClassObject_win64},
    test_util::{CALLBACK_64, ON_CALLBACK, call_win64, context_of, in_own_process},
    wbemprox::IWbemLocator,
};

const CLSID: u32 = 0x1_0000;
const IID: u32 = 0x1_0010;
const OUT: u32 = 0x1_0020;
const COOKIE: u32 = 0x1_0030;
/// The program's class factory and its table, and the object the factory makes.
const FACTORY: u32 = 0x1_0100;
const TABLE: u32 = 0x1_0200;
const PRODUCT: u64 = 0x1_0300;
/// Where the methods of our object are registered (not code: the table is only compared).
const METHODS: u32 = 0x5000;
const POISON: u64 = 0xcccc_cccc_cccc_cccc;

const S_OK: u32 = 0;
const REGDB_E_CLASSNOTREG: u32 = 0x8004_0154;
const CLSCTX_INPROC_SERVER: u64 = 1;
const REGCLS_MULTIPLEUSE: u64 = 1;

/// CLSID_WbemLocator (wbemcli.h).
const CLSID_WBEMLOCATOR: [u8; 16] = [
    0x11, 0xf8, 0x90, 0x45, 0x3a, 0x1d, 0xd0, 0x11, 0x89, 0x1f, 0, 0xaa, 0, 0x4b, 0x2e, 0x24,
];
/// IID_IUnknown and IID_IClassFactory (unknwn.h).
const IID_IUNKNOWN: [u8; 16] = [0, 0, 0, 0, 0, 0, 0, 0, 0xc0, 0, 0, 0, 0, 0, 0, 0x46];
const IID_ICLASSFACTORY: [u8; 16] = [1, 0, 0, 0, 0, 0, 0, 0, 0xc0, 0, 0, 0, 0, 0, 0, 0x46];

fn setup() -> Context {
    let mut ctx = context_of(0x20_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
    for (i, m) in IWbemLocator::EXPORTS.iter().enumerate() {
        crate::kernel32::register_export("wbemprox", m, METHODS + 16 * i as u32);
    }
    assert_eq!(
        call_win64(&mut ctx, CoInitializeEx_win64, &[0, 0]) as u32,
        S_OK
    );
    ctx
}

fn create(ctx: &mut Context, clsid: [u8; 16]) -> u32 {
    ctx.memory.write(CLSID, clsid);
    ctx.memory.write(IID, IID_IUNKNOWN);
    ctx.memory.write::<u64>(OUT, POISON);
    let args = [
        CLSID.into(),
        0,
        CLSCTX_INPROC_SERVER,
        IID.into(),
        OUT.into(),
    ];
    call_win64(ctx, CoCreateInstance_win64, &args) as u32
}

#[test]
fn an_object_of_ours_has_8_byte_pointers() {
    in_own_process(
        concat!(module_path!(), "::an_object_of_ours_has_8_byte_pointers"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            assert_eq!(create(ctx, CLSID_WBEMLOCATOR), S_OK);
            let obj = ctx.memory.read::<u64>(OUT);
            assert!(obj != 0 && obj >> 32 == 0, "{obj:#x}");
            let table = ctx.memory.read::<u64>(obj as u32);
            assert!(table != 0 && table >> 32 == 0, "{table:#x}");
            for i in 0..IWbemLocator::EXPORTS.len() as u32 {
                let method = ctx.memory.read::<u64>(table as u32 + 8 * i);
                assert_eq!(method, u64::from(METHODS + 16 * i), "slot {i}");
            }
            let call = |ctx: &mut Context, f| call_win64(ctx, f, &[obj]) as u32;
            assert_eq!(call(ctx, IWbemLocator::AddRef_win64), 2);
            assert_eq!(call(ctx, IWbemLocator::Release_win64), 1);
            assert_eq!(call(ctx, IWbemLocator::Release_win64), 0);

            // A class that doesn't exist: the whole pointer is NULL.
            assert_eq!(create(ctx, [0x5a; 16]), REGDB_E_CLASSNOTREG);
            assert_eq!(ctx.memory.read::<u64>(OUT), 0);
        },
    );
}

#[test]
fn the_programs_class_factory_is_called_through_8_byte_entries() {
    in_own_process(
        concat!(
            module_path!(),
            "::the_programs_class_factory_is_called_through_8_byte_entries"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            const CLASS: [u8; 16] = [0x77; 16];
            // IClassFactory: QueryInterface, AddRef, Release, CreateInstance, LockServer. At a
            // stride of 4 the second entry would be the first's upper half.
            ctx.memory.write::<u64>(FACTORY, TABLE.into());
            for i in 0..5 {
                ctx.memory.write::<u64>(TABLE + 8 * i, CALLBACK_64.into());
            }
            // What each call was: (rcx, what the arguments say it is).
            let calls = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
            let seen = calls.clone();
            ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, _, _| {
                    let regs = &ctx.cpu64.regs;
                    let (rcx, rdx, r8, r9) = (regs.rcx, regs.rdx, regs.r8, regs.r9);
                    let guid = |ctx: &Context, at: u64| {
                        u32::try_from(at)
                            .ok()
                            .and_then(|at| crate::guest::user_bytes(&ctx.memory, at, 16))
                            .and_then(|b| <[u8; 16]>::try_from(b).ok())
                    };
                    let mut what = "AddRef or Release";
                    if guid(ctx, rdx) == Some(IID_ICLASSFACTORY) {
                        what = "QueryInterface";
                        ctx.memory.write::<u64>(r8 as u32, rcx);
                        ctx.cpu64.regs.rax = 0;
                    } else if rdx == 0 && guid(ctx, r8) == Some(IID_IUNKNOWN) {
                        what = "CreateInstance";
                        ctx.memory.write::<u64>(r9 as u32, PRODUCT);
                        ctx.cpu64.regs.rax = 0;
                    }
                    seen.borrow_mut().push((rcx, what));
                    // Volatile registers: nothing of this call is left for the next one.
                    ctx.cpu64.regs.rdx = 0xdead;
                    ctx.cpu64.regs.r8 = 0xdead;
                    ctx.cpu64.regs.r9 = 0xdead;
                }))
            });
            ctx.memory.write(CLSID, CLASS);
            let args = [
                CLSID.into(),
                FACTORY.into(),
                CLSCTX_INPROC_SERVER,
                REGCLS_MULTIPLEUSE,
                COOKIE.into(),
            ];
            assert_eq!(
                call_win64(ctx, CoRegisterClassObject_win64, &args) as u32,
                S_OK
            );
            assert_eq!(create(ctx, CLASS), S_OK);
            assert_eq!(ctx.memory.read::<u64>(OUT), PRODUCT);
            let calls = calls.borrow();
            assert!(
                calls.iter().all(|c| c.0 == u64::from(FACTORY)),
                "{calls:x?}"
            );
            for what in ["QueryInterface", "CreateInstance", "AddRef or Release"] {
                assert!(calls.iter().any(|c| c.1 == what), "{what}: {calls:x?}");
            }
        },
    );
}
