use runtime::Context;

use crate::{
    Ptr,
    kernel32::{self, HMODULE, State},
};

pub type HRSRC = u32;
pub type HGLOBAL = u32;

fn is_intresource(x: u32) -> bool {
    x >> 16 == 0
}

impl State {
    pub fn find_resource<'ctx>(
        &self,
        ctx: &'ctx Context,
        typ: exe::ResourceName,
        name: exe::ResourceName,
    ) -> Option<&'ctx [u8]> {
        let section = &ctx.memory[self.resources.clone()];
        let span = exe::find_resource(section, typ, name)?;
        let image_base = self.image_base;
        Some(&ctx.memory[image_base + span.start..image_base + span.end])
    }

    /// `find_resource` in the module at `hmodule` (0: the exe): a translated DLL of the program
    /// (StarCraft's strings are in Local.dll), through the resource directory its mapped PE
    /// headers name. Any other handle (a winapi DLL's) looks in the exe, as before.
    pub fn find_resource_in<'ctx>(
        &self,
        ctx: &'ctx Context,
        hmodule: HMODULE,
        typ: exe::ResourceName,
        name: exe::ResourceName,
    ) -> Option<&'ctx [u8]> {
        if hmodule == 0
            || hmodule == self.image_base
            || crate::program::find_by_base(hmodule).is_none()
        {
            return self.find_resource(ctx, typ, name);
        }
        let pe = hmodule + ctx.memory.read::<u32>(hmodule + 0x3c);
        // The optional header's data directories start 0x78 after the PE signature in PE32,
        // 0x88 in PE32+ (by the optional header's magic); the resource table is the third.
        let dirs = match ctx.memory.read::<u16>(pe + 0x18) {
            0x10b => pe + 0x78,
            0x20b => pe + 0x88,
            _ => return None,
        };
        let rva = ctx.memory.read::<u32>(dirs + 2 * 8);
        let size = ctx.memory.read::<u32>(dirs + 2 * 8 + 4);
        if rva == 0 || size == 0 {
            return None;
        }
        let section = &ctx.memory[hmodule + rva..hmodule + rva + size];
        let span = exe::find_resource(section, typ, name)?;
        Some(&ctx.memory[hmodule + span.start..hmodule + span.end])
    }
}

#[win32_derive::dllexport]
pub fn FindResourceW(
    ctx: &mut Context,
    _hModule: HMODULE,
    lpName: Ptr<u16>,
    lpType: Ptr<u16>,
) -> HRSRC {
    let name = if is_intresource(lpName.addr) {
        exe::ResourceName::Id(lpName.addr)
    } else {
        exe::ResourceName::Name(&ctx.memory.read_wstr(lpName.addr))
    };
    let typ = if is_intresource(lpType.addr) {
        exe::ResourceName::Id(lpType.addr)
    } else {
        exe::ResourceName::Name(&ctx.memory.read_wstr(lpType.addr))
    };
    kernel32::find_resource_addr(ctx, name, typ)
}

#[win32_derive::dllexport]
pub fn LoadResource(_ctx: &mut Context, _hModule: HMODULE, hResInfo: HRSRC) -> HGLOBAL {
    hResInfo
}

#[win32_derive::dllexport]
pub fn LockResource(_ctx: &mut Context, hResData: HGLOBAL) -> u32 {
    hResData
}
