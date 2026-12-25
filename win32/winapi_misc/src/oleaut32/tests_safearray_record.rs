//! Unit tests for VT_RECORD SAFEARRAYs with IRecordInfo vtable callbacks.

use std::cell::RefCell;
use std::rc::Rc;

use super::tests_safearray::{IDX, OUT, SAB, set_bounds, setup};
use super::*;
use crate::test_util::{
    CALLBACK_1, CALLBACK_2, CALLBACK_3, CALLBACK_4, CALLBACK_5, ON_CALLBACK, in_own_process,
};

const VT_RECORD: u16 = 36;
const S_OK: u32 = 0;
const E_FAIL: u32 = 0x8000_4005;

#[derive(Default)]
struct RecState {
    refs: i32,
    get_size_calls: u32,
    clear_calls: Vec<u32>,
    copy_calls: Vec<(u32, u32)>,
    elem_size: u32,
    fail_get_size: bool,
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
                    ctx.cpu.regs.eax = S_OK;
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

            // PutElement / GetElement call RecordCopy with (src, dst).
            ctx.memory.write::<i32>(IDX, 2);
            assert_eq!(SafeArrayPutElement(&mut ctx, sa, IDX, 0xDEAD_BEEF), S_OK);
            let data = ctx.memory.read::<u32>(sa.wrapping_add(12));
            assert_eq!(
                state.borrow().copy_calls,
                [(0xDEAD_BEEF, data.wrapping_add(32))]
            );
            state.borrow_mut().copy_calls.clear();

            assert_eq!(SafeArrayGetElement(&mut ctx, sa, IDX, 0xCAFE_BABE), S_OK);
            assert_eq!(
                state.borrow().copy_calls,
                [(data.wrapping_add(32), 0xCAFE_BABE)]
            );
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
