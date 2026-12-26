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

/// The bytes of a resource at `span` (RVAs) in the image at `base`; None when the span wraps or
/// lies outside guest memory (a malformed .rsrc, issue 1813).
fn resource_bytes(ctx: &Context, base: u32, span: std::ops::Range<u32>) -> Option<&[u8]> {
    let start = base.checked_add(span.start)?;
    let len = span.end.checked_sub(span.start)?;
    crate::guest::bytes(&ctx.memory, start, len as usize)
}

impl State {
    pub fn find_resource<'ctx>(
        &self,
        ctx: &'ctx Context,
        typ: exe::ResourceName,
        name: exe::ResourceName,
    ) -> Option<&'ctx [u8]> {
        let r = &self.resources;
        let section =
            crate::guest::bytes(&ctx.memory, r.start, r.end.checked_sub(r.start)? as usize)?;
        let span = exe::find_resource(section, typ, name)?;
        resource_bytes(ctx, self.image_base, span)
    }

    /// find_resource in module `hmodule`: the exe's (0 or its base), or another module of the
    /// program's (a DLL holding resources, e.g. Halo's Strings.dll, StarCraft's Local.dll). Any
    /// other handle (a winapi DLL's) looks in the exe.
    pub fn find_resource_in<'ctx>(
        &self,
        ctx: &'ctx Context,
        hmodule: HMODULE,
        typ: exe::ResourceName,
        name: exe::ResourceName,
    ) -> Option<&'ctx [u8]> {
        if hmodule == 0 || hmodule == self.image_base {
            return self.find_resource(ctx, typ, name);
        }
        let Some(data) = crate::program::find_by_base(hmodule) else {
            if super::image_file::path_of(hmodule).is_some() {
                // A data-only DLL file LoadLibrary mapped: its resource directory isn't walked;
                // never the exe's resources in its place (review of k32-fixes7 071dd0f0).
                crate::faked::faked!(
                    kind: "differs",
                    "kernel32",
                    "FindResource/LoadString on a data-only DLL file LoadLibrary mapped: its resources aren't read (not found)"
                );
                return None;
            }
            return self.find_resource(ctx, typ, name);
        };
        if data.resources.is_empty() {
            return None; // (no resource directory: exe::find_resource would read past it)
        }
        let r = &data.resources;
        let section =
            crate::guest::bytes(&ctx.memory, r.start, r.end.checked_sub(r.start)? as usize)?;
        let span = exe::find_resource(section, typ, name)?;
        resource_bytes(ctx, data.base, span)
    }

    /// The languages of a resource in module `hmodule` (as find_resource_in picks the module),
    /// or the Win32 error for a type or name it lacks (exe::resource_languages).
    pub fn resource_languages_in(
        &self,
        ctx: &Context,
        hmodule: HMODULE,
        typ: Result<exe::ResourceName, u32>,
        name: Result<exe::ResourceName, u32>,
    ) -> Result<Vec<u32>, u32> {
        let range = if hmodule == 0 || hmodule == self.image_base {
            self.resources.clone()
        } else {
            match crate::program::find_by_base(hmodule) {
                Some(data) => data.resources.clone(),
                // A data-only DLL file (image_file.rs): its resources aren't read, so it has none
                // here (find_resource_in's faked! line), never the exe's.
                None if super::image_file::path_of(hmodule).is_some() => 0..0,
                None => self.resources.clone(),
            }
        };
        // No resource directory: LdrFindResourceDirectory_U's STATUS_RESOURCE_DATA_NOT_FOUND,
        // ERROR_RESOURCE_DATA_NOT_FOUND (Wine: dlls/kernelbase/loader.c EnumResourceLanguagesExW
        // looks the module's directory up first).
        let Some(section) = ctx
            .memory
            .bytes
            .get(range.start as usize..range.end as usize)
            .filter(|s| !s.is_empty())
        else {
            return Err(1812);
        };
        // Then the names (a bad "#number": ERROR_INVALID_PARAMETER), then the lookup.
        exe::resource_languages(section, typ?, name?)
    }
}

#[win32_derive::dllexport]
pub fn FindResourceW(
    ctx: &mut Context,
    hModule: HMODULE,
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
    kernel32::find_resource_addr(ctx, hModule, name, typ)
}

/// FindResourceExW: FindResourceW's lookup (note argument order: lpType before lpName;
/// language is not filtered beyond the first language entry found, matching FindResourceExA).
// Wine: dlls/kernelbase/loader.c FindResourceExW
#[win32_derive::dllexport]
pub fn FindResourceExW(
    ctx: &mut Context,
    hModule: HMODULE,
    lpType: Ptr<u16>,
    lpName: Ptr<u16>,
    wLanguage: u16,
) -> HRSRC {
    if wLanguage != 0 {
        crate::faked::faked!(
            "kernel32",
            "FindResourceExW: non-zero wLanguage ignored; returns first language entry"
        );
    }
    FindResourceW(ctx, hModule, lpName, lpType)
}

#[win32_derive::dllexport]
pub fn LoadResource(_ctx: &mut Context, _hModule: HMODULE, hResInfo: HRSRC) -> HGLOBAL {
    hResInfo
}

#[win32_derive::dllexport]
pub fn LockResource(_ctx: &mut Context, hResData: HGLOBAL) -> u32 {
    hResData
}
