//! Bounds-checked little-endian reads from one chunk, with errors in file offsets.

use crate::error::{Error, Result};

pub(crate) struct Reader<'a> {
    data: &'a [u8],
    /// The file offset of data[0].
    base: usize,
    /// How many more items (string bytes, type members) may be built from this chunk. Records may
    /// share a string, so the sum isn't bounded by the chunk's size on its own.
    budget: usize,
}

/// Records are 12 bytes and more, and share names of a few dozen characters at most; 64 times the
/// chunk's size is far above what a compiler writes and still linear in the input.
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

    pub fn spend(&mut self, items: usize, at: usize) -> Result<()> {
        self.budget = self.budget.checked_sub(items).ok_or(Error::TooMuchData {
            offset: self.file_offset(at),
        })?;
        Ok(())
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
        self.spend(len, at)?;
        Ok(rest.iter().take(len).map(|&b| char::from(b)).collect())
    }
}
