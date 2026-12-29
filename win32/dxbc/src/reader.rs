//! Bounds-checked little-endian reads from one chunk, with errors in file offsets.

use crate::error::{Error, Result};

pub(crate) struct Reader<'a> {
    data: &'a [u8],
    /// The file offset of data[0].
    base: usize,
    /// How many more bytes of memory may be asked for on behalf of this chunk.
    budget: usize,
}

/// The offsets in a chunk may name the same bytes any number of times, so its size alone bounds nothing.
/// What is built from it is charged by `vec`, `copy` and `string` before it is allocated, and past this
/// many bytes for each byte of the chunk decoding ends in an error. The largest record for its size is a
/// type of model 4.0 (16 bytes in the file, 220 here with the tables of the walk), so without sharing no
/// chunk gets to a quarter of it. The most that a recorded one is charged is 5, for structures nested a
/// hundred deep (tests/data/shaders/vs_nested_100).
const BUDGET_PER_BYTE: usize = 64;

impl<'a> Reader<'a> {
    pub fn new(data: &'a [u8], base: usize) -> Self {
        Reader {
            data,
            base,
            budget: data.len().saturating_mul(BUDGET_PER_BYTE),
        }
    }

    pub fn file_offset(&self, at: usize) -> usize {
        self.base.saturating_add(at)
    }

    pub fn u32(&self, at: usize, what: &'static str) -> Result<u32> {
        let bytes = self.data.get(at..).and_then(|d| d.first_chunk::<4>());
        bytes
            .map(|b| u32::from_le_bytes(*b))
            .ok_or(Error::Truncated {
                offset: self.file_offset(at),
                what,
            })
    }

    /// `at + index * stride + field`, as an offset for the other calls. An overflow gives an offset
    /// past any data, which those refuse.
    pub fn record(at: u32, index: u32, stride: u32, field: u32) -> usize {
        let start = u64::from(index)
            .saturating_mul(u64::from(stride))
            .saturating_add(u64::from(at));
        usize::try_from(start.saturating_add(u64::from(field))).unwrap_or(usize::MAX)
    }

    pub fn bytes(&self, at: usize, len: usize, what: &'static str) -> Result<&'a [u8]> {
        let end = at.checked_add(len);
        end.and_then(|e| self.data.get(at..e))
            .ok_or(Error::Truncated {
                offset: self.file_offset(at),
                what,
            })
    }

    /// Refuses a table that can't fit, before anything is reserved for it.
    pub fn check_table(&self, at: u32, count: u32, stride: u32, what: &'static str) -> Result<()> {
        if count != 0 && Self::record(at, count, stride, 0) > self.data.len() {
            return Err(Error::Truncated {
                offset: self.file_offset(at as usize),
                what,
            });
        }
        Ok(())
    }

    /// Charges `count` values of `T` to the budget.
    pub fn charge<T>(&mut self, count: usize, at: usize) -> Result<()> {
        let bytes = count.saturating_mul(size_of::<T>());
        self.budget = self.budget.checked_sub(bytes).ok_or(Error::TooMuchData {
            offset: self.file_offset(at),
        })?;
        Ok(())
    }

    /// An empty Vec with room for `count` values, charged to the budget. The table they come from has to
    /// be checked before.
    pub fn vec<T>(&mut self, count: usize, at: usize) -> Result<Vec<T>> {
        self.charge::<T>(count, at)?;
        Ok(Vec::with_capacity(count))
    }

    /// The bytes themselves, charged to the budget.
    pub fn copy(&mut self, at: usize, len: usize, what: &'static str) -> Result<Vec<u8>> {
        let bytes = self.bytes(at, len, what)?;
        let mut out = self.vec(len, at)?;
        out.extend_from_slice(bytes);
        Ok(out)
    }

    /// The zero-terminated string at `at`. Each byte becomes the character of the same number, so
    /// two different names never decode to the same text, whatever the encoding was.
    pub fn string(&mut self, at: u32, what: &'static str) -> Result<String> {
        let at = at as usize;
        let rest = self.data.get(at..).unwrap_or_default();
        let len = rest.iter().position(|&b| b == 0);
        let len = len.ok_or(Error::Truncated {
            offset: self.file_offset(at),
            what,
        })?;
        let bytes = rest.get(..len).unwrap_or_default();
        // The upper half of the numbers takes two bytes in UTF-8.
        let long = bytes.iter().filter(|b| !b.is_ascii()).count();
        let size = len.saturating_add(long);
        self.charge::<u8>(size, at)?;
        let mut out = String::with_capacity(size);
        out.extend(bytes.iter().map(|&b| char::from(b)));
        Ok(out)
    }
}
