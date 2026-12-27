//! An apartment's registered class objects are released on its own thread, before CoUninitialize
//! returns or the thread ends (combase's apartment_release runs in the thread that leaves),
//! whatever other threads do with COM meanwhile.

use crate::ole32::{
    CoInitializeEx, CoRegisterClassObject, CoUninitialize, TEST_APARTMENT_LEFT, thread_exiting,
};
use crate::test_util::{CALLBACK_1, CALLBACK_2, ON_CALLBACK, context, in_own_process_with_env};
use runtime::Context;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

const COINIT_APARTMENTTHREADED: u32 = 2;
const RCLSID: u32 = 0x4000;
const COOKIE: u32 = 0x4024;
const FACTORY: u32 = 0x4100;
const VTABLE: u32 = 0x4110;

/// The threads that called the class object's Release, in order.
type Releases = Arc<Mutex<Vec<u32>>>;

/// This host thread answers the class object's AddRef (CALLBACK_1) and Release (CALLBACK_2).
fn answer_calls(releases: &Releases) {
    let releases = releases.clone();
    ON_CALLBACK.with(|callback| {
        *callback.borrow_mut() = Some(Box::new(move |ctx: &mut Context, address, _| {
            if address == CALLBACK_2 {
                releases.lock().unwrap().push(ctx.thread_id);
                // (CALLBACK_2 pops two arguments, Release has one.)
                ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_sub(4);
            }
            ctx.cpu.regs.eax = 1;
        }));
    });
}

#[test]
fn an_apartment_is_released_on_its_own_thread() {
    let test = concat!(
        module_path!(),
        "::an_apartment_is_released_on_its_own_thread"
    );
    in_own_process_with_env(test, &[("THESEUS_THREADS", "parallel")], || {
        let leave: [fn(&mut Context); 2] = [CoUninitialize, thread_exiting];
        for leave in leave {
            let mut ctx = context();
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
            ctx.memory
                .write(VTABLE, [CALLBACK_1, CALLBACK_1, CALLBACK_2, CALLBACK_1]);
            ctx.memory.write(FACTORY, VTABLE);
            ctx.memory.write(RCLSID, [0x5au8; 16]);
            let releases = Releases::default();
            answer_calls(&releases);

            assert_eq!(CoInitializeEx(&mut ctx, 0, COINIT_APARTMENTTHREADED), 0);
            assert_eq!(
                CoRegisterClassObject(&mut ctx, RCLSID, FACTORY, 1, 1, COOKIE),
                0
            );
            let mut other = context();
            other.memory = ctx.memory.unsafe_clone();
            other.thread_id = 2;
            let other_ran = Arc::new(AtomicBool::new(false));
            let (seen, ran) = (releases.clone(), other_ran.clone());
            *TEST_APARTMENT_LEFT.lock().unwrap() = Some(Box::new(move || {
                std::thread::spawn(move || {
                    answer_calls(&seen);
                    assert_eq!(CoInitializeEx(&mut other, 0, COINIT_APARTMENTTHREADED), 0);
                    CoUninitialize(&mut other);
                    ran.store(true, Ordering::SeqCst);
                })
                .join()
                .unwrap();
            }));
            leave(&mut ctx);
            assert!(other_ran.load(Ordering::SeqCst));
            assert_eq!(*releases.lock().unwrap(), [ctx.thread_id]);
        }
    });
}
