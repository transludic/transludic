//! A jump to address 0 names its caller and the latest GetProcAddress that answered NULL
//! (issue 1862: wademo's MFC42 called ole32!CoRegisterMessageFilter through the NULL its
//! delay-load thunk got, and the failure said only "jmp to unknown addr 0").

use super::{CTX, NULL_PROC, null_jump_fields};
use crate::Ptr;
use crate::kernel32::{GetProcAddress, LoadLibraryA, init_state, register_export};
use crate::test_util::{context, in_own_process};

#[test]
fn null_jump_names_caller_and_null_proc() {
    in_own_process(
        concat!(module_path!(), "::null_jump_names_caller_and_null_proc"),
        || {
            let mut ctx = context();
            ctx.memory = runtime::Memory::leak_new(0x3_0000);
            ctx.memory.null_page = false;
            init_state(0x40_0000, 0..0);
            register_export("ole32.dll", "CoInitialize", 0x0100_0010);
            ctx.memory.write(0x2_0000, *b"ole32.dll\0");
            ctx.memory.write(0x2_0100, *b"CoRegisterMessageFilter\0");
            let h = LoadLibraryA(&mut ctx, Ptr::new(0x2_0000));
            assert_ne!(h, 0);
            ctx.cpu.regs.eip_context = 0x5f40_520a;
            assert_eq!(GetProcAddress(&mut ctx, h, Ptr::new(0x2_0100)), 0);
            assert_eq!(
                *NULL_PROC.lock().unwrap(),
                "ole32!CoRegisterMessageFilter from 0x5f40520a"
            );
            // `call [0x5f4ccc30]` (ff 15 disp32) at 0x1_0000; its return address on the stack.
            ctx.memory
                .write(0x1_0000, [0xffu8, 0x15, 0x30, 0xcc, 0x4c, 0x5f]);
            ctx.cpu.regs.esp = 0x2_8000;
            ctx.memory.write::<u32>(0x2_8000, 0x1_0006);
            CTX.with(|c| c.set(&ctx));
            let mut fields = String::new();
            null_jump_fields(&mut fields);
            assert_eq!(
                fields,
                ",\"caller\":\"0x10006\",\"null_proc\":\"ole32!CoRegisterMessageFilter from 0x5f40520a\""
            );
            // Not after a call (a jmp to 0 leaves no return address): no caller.
            ctx.memory.write::<u32>(0x2_8000, 0x1_0003);
            let mut fields = String::new();
            null_jump_fields(&mut fields);
            assert!(!fields.contains("caller"), "{fields}");
            CTX.with(|c| c.set(std::ptr::null()));
        },
    );
}
