//! The DXBC container: header and chunk table.
//!
//! Layout (all words little-endian), read off Wine's dlls/d3dcompiler_43/tests/blob.c (test_blob_part and
//! what the test expects of the parts cut from it) and reflection.c, and the recorded containers: "DXBC",
//! 16 bytes checksum, 1, the total size, the chunk count, then one file offset for each chunk. A chunk is its
//! tag, the size of its data, and the data.

use crate::checksum::checksum;
use crate::error::{Error, Result};
use crate::reader::Reader;

/// Where the bytes start that the checksum covers.
const HASHED_FROM: usize = 20;
const HEADER: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Chunk<'a> {
    pub tag: [u8; 4],
    /// The file offset of `data`.
    pub offset: usize,
    pub data: &'a [u8],
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Container<'a> {
    pub checksum: [u8; 16],
    /// In the order of the header's table.
    pub chunks: Vec<Chunk<'a>>,
    /// How many bytes the caller's data has after the container's own size.
    pub trailing: usize,
}

impl<'a> Container<'a> {
    /// Reads the chunk table and checks the checksum.
    pub fn parse(data: &'a [u8]) -> Result<Self> {
        let container = Self::parse_unverified(data)?;
        let hashed = data.get(HASHED_FROM..data.len().saturating_sub(container.trailing));
        let computed = checksum(hashed.unwrap_or_default());
        if computed != container.checksum {
            return Err(Error::Checksum {
                offset: 4,
                stored: container.checksum,
                computed,
            });
        }
        Ok(container)
    }

    /// Reads the chunk table and leaves the checksum alone.
    pub fn parse_unverified(data: &'a [u8]) -> Result<Self> {
        let whole = Reader::new(data, 0);
        let magic = whole.u32(0, "the container's tag")?;
        if magic.to_le_bytes() != *b"DXBC" {
            return Err(Error::Magic {
                offset: 0,
                value: magic,
            });
        }
        let mut checksum = [0; 16];
        checksum.copy_from_slice(whole.bytes(4, 16, "the checksum")?);
        let version = whole.u32(20, "the container's version")?;
        if version != 1 {
            return Err(Error::Value {
                offset: 20,
                value: version,
                what: "container version",
            });
        }
        let size = whole.u32(24, "the container's size")?;
        let own = whole.bytes(0, size as usize, "the end the container's size gives")?;
        let file = Reader::new(own, 0);
        let count = file.u32(28, "the chunk count")?;
        file.check_table(HEADER as u32, count, 4, "the chunk table")?;
        let table_end = Reader::record(HEADER as u32, count, 4, 0);

        let mut chunks = Vec::with_capacity(count as usize);
        for i in 0..count {
            let at = file.u32(Reader::record(HEADER as u32, i, 4, 0), "a chunk's offset")?;
            let tag = file.u32(at as usize, "a chunk's tag")?.to_le_bytes();
            let len = file.u32(Reader::record(at, 0, 0, 4), "a chunk's size")?;
            let offset = Reader::record(at, 0, 0, 8);
            chunks.push(Chunk {
                tag,
                offset,
                data: file.bytes(offset, len as usize, "a chunk's end")?,
            });
        }

        // No two chunks may share bytes: otherwise a small file could name one large chunk many times.
        let mut spans: Vec<(usize, usize)> = chunks
            .iter()
            .map(|c| {
                (
                    c.offset.saturating_sub(8),
                    c.offset.saturating_add(c.data.len()),
                )
            })
            .collect();
        spans.sort_unstable();
        let mut end = table_end;
        for (from, to) in spans {
            if from < end {
                return Err(Error::ChunkOverlap { offset: from });
            }
            end = to;
        }
        Ok(Container {
            checksum,
            chunks,
            trailing: data.len().saturating_sub(own.len()),
        })
    }
}
