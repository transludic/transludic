//! Windows resources section:
//! https://learn.microsoft.com/en-us/windows/win32/debug/pe-format#the-rsrc-section
//!
//! Section contains a series of IMAGE_RESOURCE_DIRECTORY.
//! Each IMAGE_RESOURCE_DIRECTORY is a header followed by series of IMAGE_RESOURCE_DIRECTORY_ENTRY.
//! Each IMAGE_RESOURCE_DIRECTORY_ENTRY is a name or id and pointer to either
//! another IMAGE_RESOURCE_DIRECTORY or resource data in IMAGE_RESOURCE_DATA_ENTRY.
//! IMAGE_RESOURCE_DATA_ENTRY measures a span of data.

#![allow(non_snake_case)]
#![allow(non_camel_case_types)]

use std::ops::Range;

use widestring::U16Str;
use zerocopy::FromBytes;

use crate::iter::iter_pod_n;

#[repr(C)]
#[derive(Debug, zerocopy::FromBytes)]
struct IMAGE_RESOURCE_DIRECTORY {
    Characteristics: u32,
    TimeDateStamp: u32,
    MajorVersion: u16,
    MinorVersion: u16,
    NumberOfNamedEntries: u16,
    NumberOfIdEntries: u16,
}

impl IMAGE_RESOURCE_DIRECTORY {
    fn entries(mem: &[u8]) -> impl Iterator<Item = IMAGE_RESOURCE_DIRECTORY_ENTRY> + '_ {
        // A directory cut short (an image without resources has an empty section): no entries.
        let Ok((header, body)) = <IMAGE_RESOURCE_DIRECTORY>::read_from_prefix(mem) else {
            return iter_pod_n::<IMAGE_RESOURCE_DIRECTORY_ENTRY>(&[], 0, 0);
        };
        let count = (header.NumberOfIdEntries + header.NumberOfNamedEntries) as u32;
        // Entries are in memory immediately after the directory.
        iter_pod_n::<IMAGE_RESOURCE_DIRECTORY_ENTRY>(body, 0, count)
    }
}

#[repr(C)]
#[derive(Debug, zerocopy::FromBytes)]
struct IMAGE_RESOURCE_DIRECTORY_ENTRY {
    Name: u32,
    OffsetToData: u32,
}

/// Top-level dir entry.
#[repr(u32)]
pub enum RT {
    CURSOR = 1,
    BITMAP = 2,
    ICON = 3,
    STRING = 6,
}

#[derive(Debug, Eq)]
pub enum ResourceName<'a> {
    Name(&'a U16Str),
    Id(u32),
}

impl<'a> PartialEq for ResourceName<'a> {
    // Case insensitive comparison is used for string names
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Name(name), Self::Name(name_other)) => {
                name.to_string().unwrap().to_ascii_lowercase()
                    == name_other.to_string().unwrap().to_ascii_lowercase()
            }
            (Self::Id(id), Self::Id(id_other)) => id == id_other,
            _ => false,
        }
    }
}

enum ResourceValue<'a> {
    Dir(&'a [u8]),
    Data(IMAGE_RESOURCE_DATA_ENTRY),
}

impl IMAGE_RESOURCE_DIRECTORY_ENTRY {
    fn name<'a>(&self, section: &'a [u8]) -> ResourceName<'a> {
        let is_id = self.Name >> 31 == 0;
        let val = self.Name & 0x7FFF_FFFF;
        if is_id {
            ResourceName::Id(val)
        } else {
            let buf = &section[val as usize..];
            let (len, buf) = <u16>::read_from_prefix(buf).unwrap();
            let buf = <[u16]>::ref_from_bytes(&buf[..len as usize * 2]).unwrap();
            let name = U16Str::from_slice(buf);
            ResourceName::Name(name)
        }
    }

    fn value<'a>(&self, section: &'a [u8]) -> ResourceValue<'a> {
        let is_directory = self.OffsetToData >> 31 == 1;
        let offset = self.OffsetToData & 0x7FFF_FFFF;
        let data = &section[offset as usize..];
        if is_directory {
            ResourceValue::Dir(data)
        } else {
            ResourceValue::Data(
                <IMAGE_RESOURCE_DATA_ENTRY>::read_from_prefix(data)
                    .unwrap()
                    .0,
            )
        }
    }
}

#[repr(C)]
#[derive(Debug, zerocopy::FromBytes)]
struct IMAGE_RESOURCE_DATA_ENTRY {
    OffsetToData: u32,
    Size: u32,
    CodePage: u32,
    Reserved: u32,
}

/// Look up a resource by its type/id values.
/// Returns the memory range within the image of the data.
pub fn find_resource(
    section: &[u8],
    query_type: ResourceName,
    query_id: ResourceName,
) -> Option<Range<u32>> {
    // Resources are structured as generic nested directories, but in practice there
    // are always exactly three levels with known semantics.
    let mut dir = IMAGE_RESOURCE_DIRECTORY::entries(section);

    let etype = dir.find(|entry| entry.name(section) == query_type)?;
    let mut dir = match etype.value(section) {
        ResourceValue::Dir(dir) => IMAGE_RESOURCE_DIRECTORY::entries(dir),
        _ => todo!(),
    };

    let eid = dir.find(|entry| entry.name(section) == query_id)?;
    let dir = match eid.value(section) {
        ResourceValue::Dir(dir) => IMAGE_RESOURCE_DIRECTORY::entries(dir),
        _ => todo!(),
    };

    // One entry per language: US English (the locale winapi reports), else language-neutral,
    // else the first. Halo's Strings.dll has eight languages, and only its English strings are
    // complete.
    let langs: Vec<_> = dir.collect();
    let lang = |id: u32| {
        langs
            .iter()
            .find(|e| e.name(section) == ResourceName::Id(id))
    };
    let first = lang(0x409).or_else(|| lang(0)).or(langs.first())?;
    let data = match first.value(section) {
        ResourceValue::Data(data) => data,
        _ => todo!(),
    };
    Some(data.OffsetToData..(data.OffsetToData + data.Size))
}

/// The language ids of a resource (its third directory level), in directory order:
/// Err(1813) without the type (ERROR_RESOURCE_TYPE_NOT_FOUND), Err(1814) without the name
/// (ERROR_RESOURCE_NAME_NOT_FOUND), as Windows' EnumResourceLanguages reports them.
pub fn resource_languages(
    section: &[u8],
    query_type: ResourceName,
    query_id: ResourceName,
) -> Result<Vec<u32>, u32> {
    let mut dir = IMAGE_RESOURCE_DIRECTORY::entries(section);
    let etype = dir
        .find(|entry| entry.name(section) == query_type)
        .ok_or(1813u32)?;
    let ResourceValue::Dir(names) = etype.value(section) else {
        return Err(1813);
    };
    let eid = IMAGE_RESOURCE_DIRECTORY::entries(names)
        .find(|entry| entry.name(section) == query_id)
        .ok_or(1814u32)?;
    let ResourceValue::Dir(langs) = eid.value(section) else {
        return Err(1814);
    };
    Ok(IMAGE_RESOURCE_DIRECTORY::entries(langs)
        .map(|e| e.Name & 0xffff)
        .collect())
}
