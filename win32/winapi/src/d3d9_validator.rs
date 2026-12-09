//! d3d9's stub shader validator (d3d9::Direct3DShaderValidatorCreate9) as its own pseudo-DLL,
//! "d3d9_validator": its methods are registered under that name, so the d3d9 builtins of
//! programs translated whole keep their numbering (they opt in with "dynamic d3d9_validator").

#![allow(non_snake_case)]

use runtime::Context;

use crate::com::{self, com_methods};

pub const DLL: &str = "d3d9_validator";

// provenance: wine-informed dlls/d3d9/d3d9_main.c shader_validator_* (lines 149-220) (borderline: see plans/PROVENANCE_INVENTORY.md)
/// The stub validator's interface (Direct3DShaderValidatorCreate9), under the pseudo-DLL
/// "d3d9_validator" so d3d9's importers keep their builtin numbering.
pub mod IDirect3DShaderValidator9 {
    use super::*;

    com_methods!(
        "IDirect3DShaderValidator9",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "Begin",
            "Instruction",
            "End"
        ]
    );

    pub static mut VTABLE: u32 = 0;

    pub fn new(ctx: &mut Context) -> u32 {
        com::new_object(
            ctx,
            DLL,
            unsafe { &mut *std::ptr::addr_of_mut!(VTABLE) },
            EXPORTS,
        )
    }

    // Wine: dlls/d3d9/d3d9_main.c shader_validator_QueryInterface
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, _this: u32, _riid: u32, ppvObject: u32) -> u32 {
        if ppvObject != 0 {
            ctx.memory.write::<u32>(ppvObject, 0);
        }
        0x8000_4002 // E_NOINTERFACE
    }

    // Wine: dlls/d3d9/d3d9_main.c shader_validator_AddRef
    #[win32_derive::dllexport]
    pub fn AddRef(_ctx: &mut Context, _this: u32) -> u32 {
        2
    }

    // Wine: dlls/d3d9/d3d9_main.c shader_validator_Release
    #[win32_derive::dllexport]
    pub fn Release(_ctx: &mut Context, _this: u32) -> u32 {
        1
    }

    // Wine: dlls/d3d9/d3d9_main.c shader_validator_Begin (a stub: S_OK)
    #[win32_derive::dllexport]
    pub fn Begin(_ctx: &mut Context, _this: u32, _callback: u32, _context: u32, _arg3: u32) -> u32 {
        crate::faked::faked!("d3d9", "IDirect3DShaderValidator9::Begin: no validation");
        0
    }

    // Wine: dlls/d3d9/d3d9_main.c shader_validator_Instruction (a stub: S_OK)
    #[win32_derive::dllexport]
    pub fn Instruction(
        _ctx: &mut Context,
        _this: u32,
        _file: u32,
        _line: u32,
        _tokens: u32,
        _token_count: u32,
    ) -> u32 {
        0
    }

    // Wine: dlls/d3d9/d3d9_main.c shader_validator_End (a stub: S_OK)
    #[win32_derive::dllexport]
    pub fn End(_ctx: &mut Context, _this: u32) -> u32 {
        0
    }
}
