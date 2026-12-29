//! A walk over the 32-bit tokens of a program, with errors in file offsets.

use crate::error::{Error, Result};

#[derive(Clone, Copy)]
pub(crate) struct Tokens<'a> {
    words: &'a [u32],
    at: usize,
    /// The file offset of words[0].
    base: usize,
}

impl<'a> Tokens<'a> {
    pub fn new(words: &'a [u32], base: usize) -> Self {
        Tokens { words, at: 0, base }
    }

    /// The file offset of the next token.
    pub fn offset(&self) -> usize {
        self.base.saturating_add(self.at.saturating_mul(4))
    }

    pub fn left(&self) -> usize {
        self.words.len().saturating_sub(self.at)
    }

    pub fn peek(&self, ahead: usize) -> Option<u32> {
        self.words.get(self.at.saturating_add(ahead)).copied()
    }

    pub fn next(&mut self, what: &'static str) -> Result<u32> {
        let word = self.peek(0).ok_or(Error::Truncated {
            offset: self.offset(),
            what,
        })?;
        self.at = self.at.saturating_add(1);
        Ok(word)
    }

    /// The next `count` tokens as a walk of their own.
    pub fn take(&mut self, count: usize, what: &'static str) -> Result<Tokens<'a>> {
        let base = self.offset();
        let end = self.at.saturating_add(count);
        let words = self
            .words
            .get(self.at..end)
            .ok_or(Error::Truncated { offset: base, what })?;
        self.at = end;
        Ok(Tokens { words, at: 0, base })
    }

    /// All tokens that are left.
    pub fn rest(&mut self) -> &'a [u32] {
        let rest = self.words.get(self.at..).unwrap_or_default();
        self.at = self.words.len();
        rest
    }
}
