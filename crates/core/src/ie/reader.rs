//! Bounded byte cursor and element iterator for Information Element blobs.
//!
//! Every read checks the remaining length and returns `None` instead of
//! panicking; nothing here allocates.

#![deny(clippy::indexing_slicing, clippy::unwrap_used, clippy::expect_used)]

/// Most elements [`Elements`] yields from one blob. A beacon carries a few
/// dozen; the cap keeps the work per BSS bounded whatever the blob says.
pub const MAX_ELEMENTS: usize = 256;

/// A forward-only cursor over a byte slice.
#[derive(Clone, Debug)]
pub struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    /// A cursor at the start of `buf`.
    pub fn new(buf: &'a [u8]) -> Reader<'a> {
        Reader { buf, pos: 0 }
    }

    /// Bytes left after the current position.
    pub fn remaining(&self) -> usize {
        self.buf.len().saturating_sub(self.pos)
    }

    /// Whether no bytes are left.
    pub fn is_empty(&self) -> bool {
        self.remaining() == 0
    }

    /// The unread rest of the buffer (does not advance).
    pub fn rest(&self) -> &'a [u8] {
        self.buf.get(self.pos..).unwrap_or(&[])
    }

    /// The next `n` bytes, advancing past them; `None` (and no advance) if
    /// fewer are left.
    pub fn bytes(&mut self, n: usize) -> Option<&'a [u8]> {
        let end = self.pos.checked_add(n)?;
        let out = self.buf.get(self.pos..end)?;
        self.pos = end;
        Some(out)
    }

    /// Skips `n` bytes; `None` (and no advance) if fewer are left.
    pub fn skip(&mut self, n: usize) -> Option<()> {
        self.bytes(n).map(|_| ())
    }

    /// One byte.
    pub fn u8(&mut self) -> Option<u8> {
        self.array::<1>().map(|[b]| b)
    }

    /// A little-endian `u16` (802.11 fields).
    pub fn u16_le(&mut self) -> Option<u16> {
        self.array::<2>().map(u16::from_le_bytes)
    }

    /// A big-endian `u16` (WPS attributes).
    pub fn u16_be(&mut self) -> Option<u16> {
        self.array::<2>().map(u16::from_be_bytes)
    }

    /// A little-endian 24-bit value.
    pub fn u24_le(&mut self) -> Option<u32> {
        self.array::<3>()
            .map(|[a, b, c]| u32::from_le_bytes([a, b, c, 0]))
    }

    /// The next `N` bytes as an array.
    pub fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.bytes(N).and_then(|s| s.try_into().ok())
    }
}

/// One Information Element: its ID and body (without the 2-byte header).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Element<'a> {
    /// Element ID.
    pub id: u8,
    /// Element body, at most 255 bytes.
    pub body: &'a [u8],
}

/// Iterator over the elements of a blob. Stops at the end of the blob, at
/// the first element whose length runs past the end (sets
/// [`Elements::truncated`]) or after [`MAX_ELEMENTS`] elements (sets
/// [`Elements::capped`]).
#[derive(Clone, Debug)]
pub struct Elements<'a> {
    reader: Reader<'a>,
    count: usize,
    truncated: bool,
    capped: bool,
}

impl<'a> Elements<'a> {
    /// Iterates over the elements of `blob`.
    pub fn new(blob: &'a [u8]) -> Elements<'a> {
        Elements {
            reader: Reader::new(blob),
            count: 0,
            truncated: false,
            capped: false,
        }
    }

    /// Whether iteration stopped on an element that ran past the end of the
    /// blob (or a lone trailing byte).
    pub fn truncated(&self) -> bool {
        self.truncated
    }

    /// Whether iteration stopped at [`MAX_ELEMENTS`] with bytes left.
    pub fn capped(&self) -> bool {
        self.capped
    }

    /// Elements yielded so far.
    pub fn yielded(&self) -> usize {
        self.count
    }
}

impl<'a> Iterator for Elements<'a> {
    type Item = Element<'a>;

    fn next(&mut self) -> Option<Element<'a>> {
        if self.reader.is_empty() || self.truncated || self.capped {
            return None;
        }
        if self.count >= MAX_ELEMENTS {
            self.capped = true;
            return None;
        }
        let parsed = (|| {
            let [id, len] = self.reader.array::<2>()?;
            let body = self.reader.bytes(usize::from(len))?;
            Some(Element { id, body })
        })();
        match parsed {
            Some(el) => {
                self.count += 1;
                Some(el)
            }
            None => {
                self.truncated = true;
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_are_bounded() {
        let mut r = Reader::new(&[1, 2, 3]);
        assert_eq!(r.u16_le(), Some(0x0201));
        assert_eq!(r.u16_le(), None);
        assert_eq!(r.u8(), Some(3));
        assert_eq!(r.u8(), None);
        assert!(r.is_empty());
        assert_eq!(r.bytes(usize::MAX), None);
    }

    #[test]
    fn elements_stop_on_truncation() {
        let blob = [0, 2, b'a', b'b', 3, 5, 1];
        let mut it = Elements::new(&blob);
        assert_eq!(it.next(), Some(Element { id: 0, body: b"ab" }));
        assert_eq!(it.next(), None);
        assert!(it.truncated());
        assert_eq!(it.yielded(), 1);
    }

    #[test]
    fn elements_are_capped() {
        let blob = [221u8, 0].repeat(MAX_ELEMENTS + 5);
        let mut it = Elements::new(&blob);
        assert_eq!(it.by_ref().count(), MAX_ELEMENTS);
        assert!(it.capped());
        assert!(!it.truncated());
    }
}
