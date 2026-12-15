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
        let count = u32::from(header.NumberOfIdEntries) + u32::from(header.NumberOfNamedEntries);
        // Entries are in memory immediately after the directory; a directory counting more than
        // its section holds (a truncated .rsrc read from a file, issue 1813) yields those it has.
        let have = (body.len() / size_of::<IMAGE_RESOURCE_DIRECTORY_ENTRY>()) as u32;
        iter_pod_n::<IMAGE_RESOURCE_DIRECTORY_ENTRY>(body, 0, count.min(have))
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
                // Unpaired surrogates compare as themselves (ASCII case folding only).
                let fold = |c: &u16| {
                    if (0x41..=0x5a).contains(c) {
                        c + 0x20
                    } else {
                        *c
                    }
                };
                name.as_slice()
                    .iter()
                    .map(fold)
                    .eq(name_other.as_slice().iter().map(fold))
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
    /// None: a name outside the section (a malformed .rsrc).
    fn name<'a>(&self, section: &'a [u8]) -> Option<ResourceName<'a>> {
        let is_id = self.Name >> 31 == 0;
        let val = self.Name & 0x7FFF_FFFF;
        if is_id {
            Some(ResourceName::Id(val))
        } else {
            let buf = section.get(val as usize..)?;
            let (len, buf) = <u16>::read_from_prefix(buf).ok()?;
            let buf = <[u16]>::ref_from_bytes(buf.get(..len as usize * 2)?).ok()?;
            Some(ResourceName::Name(U16Str::from_slice(buf)))
        }
    }

    /// None: a value outside the section.
    fn value<'a>(&self, section: &'a [u8]) -> Option<ResourceValue<'a>> {
        let is_directory = self.OffsetToData >> 31 == 1;
        let offset = self.OffsetToData & 0x7FFF_FFFF;
        let data = section.get(offset as usize..)?;
        if is_directory {
            Some(ResourceValue::Dir(data))
        } else {
            Some(ResourceValue::Data(
                <IMAGE_RESOURCE_DATA_ENTRY>::read_from_prefix(data).ok()?.0,
            ))
        }
    }

    fn is(&self, section: &[u8], query: &ResourceName) -> bool {
        self.name(section).as_ref() == Some(query)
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

    // A malformed .rsrc (data where a directory belongs, or the reverse) is "not found".
    let etype = dir.find(|entry| entry.is(section, &query_type))?;
    let Some(ResourceValue::Dir(dir)) = etype.value(section) else {
        return None;
    };
    let eid = IMAGE_RESOURCE_DIRECTORY::entries(dir).find(|entry| entry.is(section, &query_id))?;
    let Some(ResourceValue::Dir(dir)) = eid.value(section) else {
        return None;
    };

    // One entry per language: US English (the locale winapi reports), else language-neutral,
    // else the first. Halo's Strings.dll has eight languages, and only its English strings are
    // complete.
    let langs: Vec<_> = IMAGE_RESOURCE_DIRECTORY::entries(dir).collect();
    let lang = |id: u32| langs.iter().find(|e| e.is(section, &ResourceName::Id(id)));
    let first = lang(0x409).or_else(|| lang(0)).or(langs.first())?;
    let Some(ResourceValue::Data(data)) = first.value(section) else {
        return None;
    };
    let end = data.OffsetToData.checked_add(data.Size)?;
    Some(data.OffsetToData..end)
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
        .find(|entry| entry.is(section, &query_type))
        .ok_or(1813u32)?;
    let Some(ResourceValue::Dir(names)) = etype.value(section) else {
        return Err(1813);
    };
    let eid = IMAGE_RESOURCE_DIRECTORY::entries(names)
        .find(|entry| entry.is(section, &query_id))
        .ok_or(1814u32)?;
    let Some(ResourceValue::Dir(langs)) = eid.value(section) else {
        return Err(1814);
    };
    Ok(IMAGE_RESOURCE_DIRECTORY::entries(langs)
        .map(|e| e.Name & 0xffff)
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A directory header with `named` named and `ids` id entries, then the entries.
    fn dir(named: u16, ids: u16, entries: &[(u32, u32)]) -> Vec<u8> {
        let mut v = vec![0u8; 12];
        v.extend_from_slice(&named.to_le_bytes());
        v.extend_from_slice(&ids.to_le_bytes());
        for (name, off) in entries {
            v.extend_from_slice(&name.to_le_bytes());
            v.extend_from_slice(&off.to_le_bytes());
        }
        v
    }

    fn find(section: &[u8]) -> Option<Range<u32>> {
        find_resource(section, ResourceName::Id(16), ResourceName::Id(1))
    }

    // Issue 1813 item 1: a truncated or malformed .rsrc read from a file (GetFileMUIInfo) is "not
    // found", never a panic.
    #[test]
    fn truncated_directory_counts_more_entries_than_it_holds() {
        assert_eq!(find(&dir(0, 5, &[])), None);
        assert_eq!(
            resource_languages(&dir(0, 5, &[]), ResourceName::Id(16), ResourceName::Id(1)),
            Err(1813)
        );
    }

    #[test]
    fn entry_offsets_past_the_section() {
        // The type's subdirectory past the end.
        assert_eq!(find(&dir(0, 1, &[(16, 0x8000_1000)])), None);
        // A named entry whose name is past the end.
        assert_eq!(find(&dir(1, 0, &[(0x8000_1000, 0x8000_0000)])), None);
        // A name whose length runs past the end.
        let mut s = dir(1, 0, &[(0x8000_0018, 0x8000_0000)]);
        s.extend_from_slice(&0xffffu16.to_le_bytes());
        assert_eq!(find(&s), None);
        // A data entry cut short.
        let mut s = dir(0, 1, &[(16, 0x8000_0018)]);
        s.extend(dir(0, 1, &[(1, 0x8000_0030)]));
        s.extend(dir(0, 1, &[(0x409, 0x48)]));
        s.extend_from_slice(&[0; 4]);
        assert_eq!(find(&s), None);
    }

    #[test]
    fn data_where_a_directory_belongs() {
        // Type level points at data, name level points at data.
        assert_eq!(find(&dir(0, 1, &[(16, 0x18)])), None);
        let mut s = dir(0, 1, &[(16, 0x8000_0018)]);
        s.extend(dir(0, 1, &[(1, 0x30)]));
        assert_eq!(find(&s), None);
        // Language level points at a directory.
        let mut s = dir(0, 1, &[(16, 0x8000_0018)]);
        s.extend(dir(0, 1, &[(1, 0x8000_0030)]));
        s.extend(dir(0, 1, &[(0x409, 0x8000_0000)]));
        assert_eq!(find(&s), None);
    }

    #[test]
    fn data_span_that_wraps() {
        let mut s = dir(0, 1, &[(16, 0x8000_0018)]);
        s.extend(dir(0, 1, &[(1, 0x8000_0030)]));
        s.extend(dir(0, 1, &[(0x409, 0x48)]));
        for v in [0xffff_f000u32, 0x2000, 0, 0] {
            s.extend_from_slice(&v.to_le_bytes());
        }
        assert_eq!(find(&s), None);
        // A good one for contrast.
        let n = s.len();
        s[n - 16..n - 12].copy_from_slice(&0x1000u32.to_le_bytes());
        assert_eq!(find(&s), Some(0x1000..0x3000));
    }

    #[test]
    fn unpaired_surrogate_names_compare() {
        let a = [0xd800u16];
        let b = [0xd800u16];
        assert_eq!(
            ResourceName::Name(U16Str::from_slice(&a)),
            ResourceName::Name(U16Str::from_slice(&b))
        );
        let c = [u16::from(b'a')];
        let d = [u16::from(b'A')];
        assert_eq!(
            ResourceName::Name(U16Str::from_slice(&c)),
            ResourceName::Name(U16Str::from_slice(&d))
        );
    }
}
