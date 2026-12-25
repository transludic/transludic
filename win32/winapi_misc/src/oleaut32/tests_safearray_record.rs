//! Unit tests for VT_RECORD SAFEARRAYs with IRecordInfo vtable callbacks.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use super::tests_safearray::{IDX, OUT, SAB, VAL, set_bounds, setup};
use super::*;
use crate::test_util::{
    CALLBACK_1, CALLBACK_2, CALLBACK_3, CALLBACK_4, CALLBACK_5, ON_CALLBACK, in_own_process,
};

const VT_RECORD: u16 = 36;
const VT_ARRAY: u16 = 0x2000;
const VT_BYREF: u16 = 0x4000;
const S_OK: u32 = 0;
const S_FALSE: u32 = 1;
const E_FAIL: u32 = 0x8000_4005;
const E_INVALIDARG: u32 = 0x8007_0057;

#[derive(Default)]
struct RecState {
    refs: i32,
    get_size_calls: u32,
    clear_calls: Vec<u32>,
    copy_calls: Vec<(u32, u32)>,
    elem_size: u32,
    fail_get_size: bool,
    copy_hr: u32,
}

fn setup_record_info(ctx: &mut Context, state: Rc<RefCell<RecState>>) -> u32 {
    const OBJ: u32 = 0x9500;
    const VTBL: u32 = 0x9600;
    ctx.memory.write::<u32>(OBJ, VTBL);
    // Slot 1: AddRef (1 arg) -> CALLBACK_1
    // Slot 2: Release (1 arg) -> CALLBACK_4 (adjusts esp by -12)
    // Slot 4: RecordClear (2 args) -> CALLBACK_2
    // Slot 5: RecordCopy (3 args) -> CALLBACK_3
    // Slot 8: GetSize (2 args) -> CALLBACK_5 (adjusts esp by -12)
    let slots = [
        (1u32, CALLBACK_1),
        (2, CALLBACK_4),
        (4, CALLBACK_2),
        (5, CALLBACK_3),
        (8, CALLBACK_5),
    ];
    for (slot, cb) in slots {
        ctx.memory
            .write::<u32>(VTBL.wrapping_add(slot.wrapping_mul(4)), cb);
    }
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx, addr, args| {
            let mut s = state.borrow_mut();
            match addr {
                CALLBACK_1 => {
                    s.refs = s.refs.wrapping_add(1);
                    ctx.cpu.regs.eax = s.refs as u32;
                }
                CALLBACK_4 => {
                    ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_sub(12);
                    s.refs = s.refs.wrapping_sub(1);
                    ctx.cpu.regs.eax = s.refs as u32;
                }
                CALLBACK_2 => {
                    s.clear_calls.push(args.get(1).copied().unwrap_or(0));
                    ctx.cpu.regs.eax = S_OK;
                }
                CALLBACK_3 => {
                    let src = args.get(1).copied().unwrap_or(0);
                    let dst = args.get(2).copied().unwrap_or(0);
                    s.copy_calls.push((src, dst));
                    ctx.cpu.regs.eax = s.copy_hr;
                }
                CALLBACK_5 => {
                    ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_sub(12);
                    s.get_size_calls = s.get_size_calls.wrapping_add(1);
                    let pcb = args.get(1).copied().unwrap_or(0);
                    if pcb != 0 {
                        ctx.memory.write::<u32>(pcb, s.elem_size);
                    }
                    ctx.cpu.regs.eax = if s.fail_get_size { E_FAIL } else { S_OK };
                }
                _ => {}
            }
        }));
    });
    OBJ
}

#[test]
fn vt_record_create_put_get_copy_destroy() {
    in_own_process(
        concat!(module_path!(), "::vt_record_create_put_get_copy_destroy"),
        || {
            let mut ctx = setup();
            let state = Rc::new(RefCell::new(RecState {
                refs: 1,
                elem_size: 16,
                ..Default::default()
            }));
            let irec = setup_record_info(&mut ctx, Rc::clone(&state));
            set_bounds(&mut ctx, &[(4, 0)]);

            // CreateEx with VT_RECORD calls GetSize, sets cbElements, AddRefs IRecordInfo.
            let sa = SafeArrayCreateEx(&mut ctx, VT_RECORD, 1, SAB, irec);
            assert_ne!(sa, 0);
            assert_eq!(SafeArrayGetElemsize(&mut ctx, sa), 16);
            assert_eq!(state.borrow().get_size_calls, 1);
            assert_eq!(state.borrow().refs, 2);
            assert_eq!(ctx.memory.read::<u32>(sa.wrapping_sub(4)), irec);

            // PutElement / GetElement call RecordCopy with (src, dst) for valid mapped buffers.
            ctx.memory.write::<i32>(IDX, 2);
            assert_eq!(SafeArrayPutElement(&mut ctx, sa, IDX, VAL), S_OK);
            let data = ctx.memory.read::<u32>(sa.wrapping_add(12));
            assert_eq!(state.borrow().copy_calls, [(VAL, data.wrapping_add(32))]);
            state.borrow_mut().copy_calls.clear();

            assert_eq!(SafeArrayGetElement(&mut ctx, sa, IDX, OUT), S_OK);
            assert_eq!(state.borrow().copy_calls, [(data.wrapping_add(32), OUT)]);
            state.borrow_mut().copy_calls.clear();

            // CopyData calls RecordCopy for all 4 elements without clearing first.
            let sa2 = SafeArrayCreateEx(&mut ctx, VT_RECORD, 1, SAB, irec);
            assert_ne!(sa2, 0);
            assert_eq!(state.borrow().refs, 3);
            assert_eq!(SafeArrayCopyData(&mut ctx, sa, sa2), S_OK);
            assert_eq!(state.borrow().copy_calls.len(), 4);
            assert!(state.borrow().clear_calls.is_empty());

            // SafeArrayCopy creates a new VT_RECORD array with cbElements = 16.
            state.borrow_mut().copy_calls.clear();
            assert_eq!(SafeArrayCopy(&mut ctx, sa, OUT), S_OK);
            let sa3 = ctx.memory.read::<u32>(OUT);
            assert_ne!(sa3, 0);
            assert_eq!(SafeArrayGetElemsize(&mut ctx, sa3), 16);
            assert_eq!(state.borrow().copy_calls.len(), 4);
            assert_eq!(state.borrow().refs, 4);

            // Destroy calls RecordClear on every element and releases IRecordInfo.
            assert_eq!(SafeArrayDestroy(&mut ctx, sa3), S_OK);
            assert_eq!(state.borrow().clear_calls.len(), 4);
            assert_eq!(state.borrow().refs, 3);
            assert_eq!(SafeArrayDestroy(&mut ctx, sa2), S_OK);
            assert_eq!(SafeArrayDestroy(&mut ctx, sa), S_OK);
            assert_eq!(state.borrow().refs, 1);

            // GetSize failing still creates array using written size (Win32/Wine behavior).
            state.borrow_mut().fail_get_size = true;
            state.borrow_mut().elem_size = 24;
            state.borrow_mut().clear_calls.clear();
            let sav = SafeArrayCreateVectorEx(&mut ctx, VT_RECORD, 0, 3, irec);
            assert_ne!(sav, 0);
            assert_eq!(SafeArrayGetElemsize(&mut ctx, sav), 24);
            assert_eq!(state.borrow().refs, 2);
            assert_eq!(SafeArrayDestroy(&mut ctx, sav), S_OK);
            assert_eq!(state.borrow().clear_calls.len(), 3);
            assert_eq!(state.borrow().refs, 1);

            // SafeArrayDestroyDescriptor on a VT_RECORD vector must call RecordClear on every
            // element BEFORE releasing IRecordInfo.
            state.borrow_mut().clear_calls.clear();
            let sav2 = SafeArrayCreateVectorEx(&mut ctx, VT_RECORD, 0, 3, irec);
            assert_ne!(sav2, 0);
            assert_eq!(state.borrow().refs, 2);
            assert_eq!(SafeArrayDestroyDescriptor(&mut ctx, sav2), S_OK);
            assert_eq!(state.borrow().clear_calls.len(), 3);
            assert_eq!(state.borrow().refs, 1);
        },
    );
}

fn install_shared_record_callbacks(state: Arc<Mutex<RecState>>) {
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx, addr, args| {
            let mut s = state.lock().unwrap();
            match addr {
                CALLBACK_1 => {
                    s.refs = s.refs.wrapping_add(1);
                    ctx.cpu.regs.eax = s.refs as u32;
                }
                CALLBACK_4 => {
                    ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_sub(12);
                    s.refs = s.refs.wrapping_sub(1);
                    ctx.cpu.regs.eax = s.refs as u32;
                }
                CALLBACK_2 => {
                    s.clear_calls.push(args.get(1).copied().unwrap_or(0));
                    ctx.cpu.regs.eax = S_OK;
                }
                CALLBACK_3 => {
                    let src = args.get(1).copied().unwrap_or(0);
                    let dst = args.get(2).copied().unwrap_or(0);
                    s.copy_calls.push((src, dst));
                    ctx.cpu.regs.eax = s.copy_hr;
                }
                CALLBACK_5 => {
                    ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_sub(12);
                    s.get_size_calls = s.get_size_calls.wrapping_add(1);
                    let pcb = args.get(1).copied().unwrap_or(0);
                    if pcb != 0 {
                        ctx.memory.write::<u32>(pcb, s.elem_size);
                    }
                    ctx.cpu.regs.eax = if s.fail_get_size { E_FAIL } else { S_OK };
                }
                _ => {}
            }
        }));
    });
}

#[test]
fn m9_vt_record_across_two_threads() {
    in_own_process(
        concat!(module_path!(), "::m9_vt_record_across_two_threads"),
        || {
            let mut ctx = setup();
            let state = Arc::new(Mutex::new(RecState {
                refs: 1,
                elem_size: 16,
                ..Default::default()
            }));
            const OBJ: u32 = 0x9500;
            const VTBL: u32 = 0x9600;
            ctx.memory.write::<u32>(OBJ, VTBL);
            for (slot, cb) in [
                (1u32, CALLBACK_1),
                (2, CALLBACK_4),
                (4, CALLBACK_2),
                (5, CALLBACK_3),
                (8, CALLBACK_5),
            ] {
                ctx.memory
                    .write::<u32>(VTBL.wrapping_add(slot.wrapping_mul(4)), cb);
            }
            install_shared_record_callbacks(Arc::clone(&state));
            set_bounds(&mut ctx, &[(3, 0)]);

            // Thread 1 creates the VT_RECORD SAFEARRAY.
            let sa = SafeArrayCreateEx(&mut ctx, VT_RECORD, 1, SAB, OBJ);
            assert_ne!(sa, 0);
            assert_eq!(state.lock().unwrap().refs, 2);

            // Thread 2 copies and destroys it; RECORD_INFOS must be process-wide, not thread-local.
            let state2 = Arc::clone(&state);
            std::thread::spawn(move || {
                install_shared_record_callbacks(Arc::clone(&state2));
                assert_eq!(SafeArrayCopy(&mut ctx, sa, OUT), S_OK);
                let copy = ctx.memory.read::<u32>(OUT);
                assert_ne!(copy, 0);
                assert_eq!(state2.lock().unwrap().copy_calls.len(), 3);
                assert_eq!(SafeArrayDestroy(&mut ctx, copy), S_OK);
                assert_eq!(SafeArrayDestroy(&mut ctx, sa), S_OK);
                assert_eq!(state2.lock().unwrap().clear_calls.len(), 6);
                assert_eq!(state2.lock().unwrap().refs, 1);
            })
            .join()
            .expect("thread 2 panicked");
        },
    );
}

#[test]
fn m10_record_copy_returns_s_false() {
    in_own_process(
        concat!(module_path!(), "::m10_record_copy_returns_s_false"),
        || {
            let mut ctx = setup();
            let state = Rc::new(RefCell::new(RecState {
                refs: 1,
                elem_size: 16,
                copy_hr: S_FALSE,
                ..Default::default()
            }));
            let irec = setup_record_info(&mut ctx, Rc::clone(&state));
            set_bounds(&mut ctx, &[(2, 0)]);

            let sa = SafeArrayCreateEx(&mut ctx, VT_RECORD, 1, SAB, irec);
            assert_ne!(sa, 0);

            // SafeArrayCopy treats S_FALSE (1) as SUCCEEDED (not FAILED).
            ctx.memory.write::<u32>(OUT, 0);
            let hr = SafeArrayCopy(&mut ctx, sa, OUT);
            assert_eq!(hr, S_FALSE);
            let copied = ctx.memory.read::<u32>(OUT);
            assert_ne!(copied, 0);
            assert_eq!(state.borrow().copy_calls.len(), 2);
            assert_eq!(SafeArrayDestroy(&mut ctx, copied), S_OK);

            // VariantChangeTypeEx on VT_ARRAY|VT_RECORD succeeds when SafeArrayCopy returns S_FALSE.
            let dst = VAL.wrapping_add(32);
            ctx.memory
                .write::<[u32; 4]>(VAL, [u32::from(VT_ARRAY | VT_RECORD), 0, sa, 0]);
            ctx.memory.write::<[u32; 4]>(dst, [0; 4]);
            assert_eq!(
                VariantChangeTypeEx(&mut ctx, dst, VAL, 0, 0, VT_ARRAY | VT_RECORD),
                S_OK
            );
            assert_eq!(ctx.memory.read::<u16>(dst), VT_ARRAY | VT_RECORD);
            assert_ne!(ctx.memory.read::<u32>(dst.wrapping_add(8)), 0);
            assert_eq!(VariantClear(&mut ctx, dst), S_OK);

            // VariantCopyInd on VT_ARRAY|VT_RECORD|VT_BYREF succeeds when SafeArrayCopy returns S_FALSE.
            let psa_slot = VAL.wrapping_add(64);
            ctx.memory.write::<u32>(psa_slot, sa);
            ctx.memory.write::<[u32; 4]>(
                VAL,
                [u32::from(VT_ARRAY | VT_RECORD | VT_BYREF), 0, psa_slot, 0],
            );
            ctx.memory.write::<[u32; 4]>(dst, [0; 4]);
            assert_eq!(VariantCopyInd(&mut ctx, dst, VAL), S_FALSE);
            assert_eq!(ctx.memory.read::<u16>(dst), VT_ARRAY | VT_RECORD);
            assert_ne!(ctx.memory.read::<u32>(dst.wrapping_add(8)), 0);
            assert_eq!(VariantClear(&mut ctx, dst), S_OK);
            assert_eq!(SafeArrayDestroy(&mut ctx, sa), S_OK);
        },
    );
}

#[test]
fn m15_record_bounds_checked_before_loop() {
    in_own_process(
        concat!(module_path!(), "::m15_record_bounds_checked_before_loop"),
        || {
            let mut ctx = setup();
            let state = Rc::new(RefCell::new(RecState {
                refs: 1,
                elem_size: 16,
                ..Default::default()
            }));
            let irec = setup_record_info(&mut ctx, Rc::clone(&state));
            set_bounds(&mut ctx, &[(2, 0)]);

            let sa1 = SafeArrayCreateEx(&mut ctx, VT_RECORD, 1, SAB, irec);
            let sa2 = SafeArrayCreateEx(&mut ctx, VT_RECORD, 1, SAB, irec);
            assert_ne!(sa1, 0);
            assert_ne!(sa2, 0);

            // Corrupt pvData on sa1 to point outside guest memory: SafeArrayCopyData and
            // SafeArrayDestroyData must fail with E_INVALIDARG before calling RecordCopy/RecordClear.
            let orig_data = ctx.memory.read::<u32>(sa1.wrapping_add(12));
            ctx.memory.write::<u32>(sa1.wrapping_add(12), 0xffff_f000);
            assert_eq!(SafeArrayCopyData(&mut ctx, sa1, sa2), E_INVALIDARG);
            assert!(state.borrow().copy_calls.is_empty());

            assert_eq!(SafeArrayDestroyData(&mut ctx, sa1), E_INVALIDARG);
            assert!(state.borrow().clear_calls.is_empty());

            // Restore and clean up.
            ctx.memory.write::<u32>(sa1.wrapping_add(12), orig_data);
            assert_eq!(SafeArrayDestroy(&mut ctx, sa1), S_OK);
            assert_eq!(SafeArrayDestroy(&mut ctx, sa2), S_OK);
        },
    );
}

#[test]
fn x10_record_put_get_pointer_bounds_and_zero_size_refused() {
    in_own_process(
        concat!(
            module_path!(),
            "::x10_record_put_get_pointer_bounds_and_zero_size_refused"
        ),
        || {
            let mut ctx = setup();
            let state = Rc::new(RefCell::new(RecState {
                refs: 1,
                elem_size: 16,
                ..Default::default()
            }));
            let irec = setup_record_info(&mut ctx, Rc::clone(&state));
            set_bounds(&mut ctx, &[(2, 0)]);

            let sa1 = SafeArrayCreateEx(&mut ctx, VT_RECORD, 1, SAB, irec);
            let sa2 = SafeArrayCreateEx(&mut ctx, VT_RECORD, 1, SAB, irec);
            assert_ne!(sa1, 0);
            assert_ne!(sa2, 0);
            ctx.memory.write::<i32>(IDX, 0);

            // Unreadable caller buffer must be refused before invoking RecordCopy.
            assert_eq!(
                SafeArrayPutElement(&mut ctx, sa1, IDX, 0xDEAD_BEEF),
                E_INVALIDARG
            );
            assert_eq!(
                SafeArrayGetElement(&mut ctx, sa1, IDX, 0xCAFE_BABE),
                E_INVALIDARG
            );
            assert!(state.borrow().copy_calls.is_empty());

            // Corrupt cbElements = 0: PutElement, GetElement, CopyData, and DestroyData must
            // refuse with E_INVALIDARG without calling RecordCopy or RecordClear.
            ctx.memory.write::<u32>(sa1.wrapping_add(4), 0);
            assert_eq!(SafeArrayPutElement(&mut ctx, sa1, IDX, VAL), E_INVALIDARG);
            assert_eq!(SafeArrayGetElement(&mut ctx, sa1, IDX, OUT), E_INVALIDARG);
            assert_eq!(SafeArrayCopyData(&mut ctx, sa1, sa2), E_INVALIDARG);
            assert_eq!(SafeArrayDestroyData(&mut ctx, sa1), E_INVALIDARG);
            assert!(state.borrow().copy_calls.is_empty());
            assert!(state.borrow().clear_calls.is_empty());

            // Restore cbElements and clean up.
            ctx.memory.write::<u32>(sa1.wrapping_add(4), 16);
            assert_eq!(SafeArrayDestroy(&mut ctx, sa1), S_OK);
            assert_eq!(SafeArrayDestroy(&mut ctx, sa2), S_OK);
        },
    );
}
