//! A buffer cut into entries by end offsets, shared by [`Strings`] and
//! [`Patterns`].
//!
//! [`Strings`]: crate::index::Strings
//! [`Patterns`]: crate::schedule::Patterns

use alloc::string::String;
use alloc::vec::Vec;
use core::ops::Range;

/// The byte buffer behind a [`Table`].
pub(crate) trait Buffer: Default {
    type Entry: ?Sized;

    fn as_bytes(&self) -> &[u8];
    fn heap_bytes(&self) -> usize;
    fn slice(&self, range: Range<usize>) -> &Self::Entry;
}

impl Buffer for String {
    type Entry = str;

    fn as_bytes(&self) -> &[u8] {
        String::as_bytes(self)
    }

    fn heap_bytes(&self) -> usize {
        self.capacity()
    }

    fn slice(&self, range: Range<usize>) -> &str {
        &self[range]
    }
}

impl Buffer for Vec<u8> {
    type Entry = [u8];

    fn as_bytes(&self) -> &[u8] {
        self
    }

    fn heap_bytes(&self) -> usize {
        self.capacity()
    }

    fn slice(&self, range: Range<usize>) -> &[u8] {
        &self[range]
    }
}

/// Entries stored back to back in `bytes`, with the end offset of each in
/// `ends`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Table<B> {
    pub(crate) bytes: B,
    pub(crate) ends: Vec<u32>,
}

impl<B: Buffer> Table<B> {
    /// Entry `i`.
    pub(crate) fn get(&self, i: usize) -> &B::Entry {
        let start = if i == 0 { 0 } else { self.ends[i - 1] as usize };
        self.bytes.slice(start..self.ends[i] as usize)
    }

    /// Number of entries.
    pub(crate) fn len(&self) -> usize {
        self.ends.len()
    }

    /// True when the table holds no entries.
    pub(crate) fn is_empty(&self) -> bool {
        self.ends.is_empty()
    }

    /// Heap bytes held, for memory accounting.
    pub(crate) fn heap_bytes(&self) -> usize {
        self.bytes.heap_bytes() + self.ends.capacity() * core::mem::size_of::<u32>()
    }

    /// All bytes back to back, and each entry's end offset.
    pub(crate) fn raw_parts(&self) -> (&[u8], &[u32]) {
        (self.bytes.as_bytes(), &self.ends)
    }

    /// All bytes as one entry slice.
    pub(crate) fn whole(&self) -> &B::Entry {
        self.bytes.slice(0..self.bytes.as_bytes().len())
    }

    /// Rebuilds a table from its raw parts, or `None` if the offsets don't
    /// split `bytes`.
    pub(crate) fn from_raw_parts(bytes: B, ends: Vec<u32>) -> Option<Self> {
        let monotonic = ends.windows(2).all(|w| w[0] <= w[1]);
        let fits = ends
            .last()
            .is_none_or(|&e| e as usize == bytes.as_bytes().len());
        (monotonic && fits).then_some(Table { bytes, ends })
    }
}
