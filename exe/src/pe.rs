//! Parsing PE files.

use anyhow::{anyhow, bail};
use zerocopy::FromBytes;

pub use crate::file::*;
use crate::iter::iter_pod_n;

#[derive(Debug)]
pub struct PE {
    pub header: IMAGE_FILE_HEADER,
    /// The optional header. For a PE32+ (64-bit) image, its fields common to both formats;
    /// `ImageBase` there is truncated, see `image_base`.
    pub opt_header: IMAGE_OPTIONAL_HEADER32,
    /// 32 for PE32 (i386), 64 for PE32+ (x86-64).
    pub bits: u32,
    /// Preferred load address.
    pub image_base: u64,
    pub data_directory: Box<[IMAGE_DATA_DIRECTORY]>,
    pub sections: Box<[IMAGE_SECTION_HEADER]>,
}

impl PE {
    pub fn get_data_directory(
        &self,
        entry: IMAGE_DIRECTORY_ENTRY,
    ) -> Option<&IMAGE_DATA_DIRECTORY> {
        let dir = self.data_directory.get(entry as usize)?;
        if dir.VirtualAddress == 0 {
            return None;
        }
        Some(dir)
    }
}

pub fn has_pe_signature(buf: &[u8]) -> bool {
    buf[..4] == *b"PE\0\0"
}

/// Wine: dlls/ntdll/unix/virtual.c map_image_into_view (and server/mapping.c
/// get_section_sizes): the size a section is mapped and protected with, its VirtualSize
/// (SizeOfRawData without one, as Watcom-linked images have) rounded up to
/// max(SectionAlignment - 1, page mask) + 1; at most that much of its raw data is loaded.
/// The one copy tc's and pe-interp's loaders and winapi's interpreter code ranges use (issues
/// 1912, 2104).
pub fn section_map_size(vsize: u32, raw_size: u32, section_alignment: u32) -> u64 {
    let mask = u64::from(section_alignment.saturating_sub(1).max(0xfff));
    let size = u64::from(if vsize != 0 { vsize } else { raw_size });
    (size + mask) & !mask
}

/// The PE signature, file header and optional header (PE32 or PE32+, the latter converted to
/// the PE32 layout plus its 64-bit image base), and the rest of the buffer.
fn pe_header(
    buf: &[u8],
) -> anyhow::Result<(IMAGE_FILE_HEADER, IMAGE_OPTIONAL_HEADER32, u64, &[u8])> {
    let (signature, buf) = <[u8; 4]>::read_from_prefix(buf).unwrap();
    if signature != *b"PE\0\0" {
        bail!(
            "invalid PE signature; wanted 'PE\\0\\0', got {:x?}",
            signature
        );
    }
    let (header, buf) = <IMAGE_FILE_HEADER>::read_from_prefix(buf).unwrap();
    const MACHINE_I386: u16 = 0x14c;
    const MACHINE_AMD64: u16 = 0x8664;
    match header.Machine {
        MACHINE_I386 => {
            let (opt, buf) = <IMAGE_OPTIONAL_HEADER32>::read_from_prefix(buf).unwrap();
            let base = opt.ImageBase as u64;
            Ok((header, opt, base, buf))
        }
        MACHINE_AMD64 => {
            let (o, buf) = <IMAGE_OPTIONAL_HEADER64>::read_from_prefix(buf).unwrap();
            if o.Magic != 0x20b {
                bail!(
                    "x86-64 image without a PE32+ optional header (magic {:#x})",
                    o.Magic
                );
            }
            let opt = IMAGE_OPTIONAL_HEADER32 {
                Magic: o.Magic,
                MajorLinkerVersion: o.MajorLinkerVersion,
                MinorLinkerVersion: o.MinorLinkerVersion,
                SizeOfCode: o.SizeOfCode,
                SizeOfInitializedData: o.SizeOfInitializedData,
                SizeOfUninitializedData: o.SizeOfUninitializedData,
                AddressOfEntryPoint: o.AddressOfEntryPoint,
                BaseOfCode: o.BaseOfCode,
                BaseOfData: 0,
                ImageBase: o.ImageBase as u32,
                SectionAlignment: o.SectionAlignment,
                FileAlignment: o.FileAlignment,
                MajorOperatingSystemVersion: o.MajorOperatingSystemVersion,
                MinorOperatingSystemVersion: o.MinorOperatingSystemVersion,
                MajorImageVersion: o.MajorImageVersion,
                MinorImageVersion: o.MinorImageVersion,
                MajorSubsystemVersion: o.MajorSubsystemVersion,
                MinorSubsystemVersion: o.MinorSubsystemVersion,
                Win32VersionValue: o.Win32VersionValue,
                SizeOfImage: o.SizeOfImage,
                SizeOfHeaders: o.SizeOfHeaders,
                CheckSum: o.CheckSum,
                Subsystem: o.Subsystem,
                DllCharacteristics: o.DllCharacteristics,
                SizeOfStackReserve: o.SizeOfStackReserve.min(u32::MAX as u64) as u32,
                SizeOfStackCommit: o.SizeOfStackCommit.min(u32::MAX as u64) as u32,
                SizeOfHeapReserve: o.SizeOfHeapReserve.min(u32::MAX as u64) as u32,
                SizeOfHeapCommit: o.SizeOfHeapCommit.min(u32::MAX as u64) as u32,
                LoaderFlags: o.LoaderFlags,
                NumberOfRvaAndSizes: o.NumberOfRvaAndSizes,
            };
            Ok((header, opt, o.ImageBase, buf))
        }
        m => bail!("bad machine; wanted {MACHINE_I386:x} or {MACHINE_AMD64:x}, got {m:x}"),
    }
}

fn pe_data_directory<'a>(
    opt: &IMAGE_OPTIONAL_HEADER32,
    buf: &'a [u8],
) -> anyhow::Result<(Box<[IMAGE_DATA_DIRECTORY]>, &'a [u8])> {
    let data_directory =
        iter_pod_n::<IMAGE_DATA_DIRECTORY>(buf, 0, opt.NumberOfRvaAndSizes).collect();
    let buf =
        &buf[(std::mem::size_of::<IMAGE_DATA_DIRECTORY>() * opt.NumberOfRvaAndSizes as usize)..];
    Ok((data_directory, buf))
}

fn pe_sections<'a>(
    header: &IMAGE_FILE_HEADER,
    buf: &'a [u8],
) -> anyhow::Result<(Box<[IMAGE_SECTION_HEADER]>, &'a [u8])> {
    let sections =
        iter_pod_n::<IMAGE_SECTION_HEADER>(buf, 0, header.NumberOfSections as u32).collect();
    let buf =
        &buf[(std::mem::size_of::<IMAGE_SECTION_HEADER>() * header.NumberOfSections as usize)..];
    Ok((sections, buf))
}

impl PE {
    pub fn parse(buf: &[u8]) -> anyhow::Result<PE> {
        let (header, opt_header, image_base, buf) =
            pe_header(buf).map_err(|err| anyhow!("reading PE header: {}", err))?;
        let (data_directory, buf) = pe_data_directory(&opt_header, buf)
            .map_err(|err| anyhow!("reading data directory: {}", err))?;
        let (sections, _) =
            pe_sections(&header, buf).map_err(|err| anyhow!("reading sections: {}", err))?;
        let bits = if opt_header.Magic == 0x20b { 64 } else { 32 };
        Ok(PE {
            header,
            opt_header,
            bits,
            image_base,
            data_directory,
            sections,
        })
    }
}
