//! Big-endian field access and a bounded packet writer.
//!
//! Every read is checked and returns `None` when the field does not fit, so the
//! parsers built on top cannot panic on any input. The writer works in a
//! caller-supplied buffer and never allocates.

use crate::Error;

/// Reads a big-endian `u16` at `offset`, or `None` if it does not fit.
#[inline]
pub fn u16_at(data: &[u8], offset: usize) -> Option<u16> {
    let end = offset.checked_add(2)?;
    let bytes = data.get(offset..end)?;
    Some(u16::from_be_bytes([bytes[0], bytes[1]]))
}

/// Reads a big-endian `u32` at `offset`, or `None` if it does not fit.
#[inline]
pub fn u32_at(data: &[u8], offset: usize) -> Option<u32> {
    let end = offset.checked_add(4)?;
    let bytes = data.get(offset..end)?;
    Some(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

/// The NUL-terminated string a pointer refers to: the bytes from `pointer` up
/// to (not including) the first NUL.
///
/// Fails when the pointer is below `minimum` (it would point into a fixed
/// part of the packet), outside the packet, or the string is not terminated.
/// A pointer of 0 is reported as [`Error::BadPointer`]; callers that treat 0 as
/// "absent" check for it first.
pub fn c_string(packet: &[u8], pointer: u16, minimum: usize) -> Result<&[u8], Error> {
    let start = usize::from(pointer);
    if pointer == 0 || start < minimum {
        return Err(Error::BadPointer);
    }
    let tail = packet.get(start..).ok_or(Error::BadPointer)?;
    let end = tail
        .iter()
        .position(|&b| b == 0)
        .ok_or(Error::Unterminated)?;
    Ok(&tail[..end])
}

/// Like [`c_string`], but a pointer of 0 means "absent".
pub fn optional_c_string(
    packet: &[u8],
    pointer: u16,
    minimum: usize,
) -> Result<Option<&[u8]>, Error> {
    if pointer == 0 {
        Ok(None)
    } else {
        c_string(packet, pointer, minimum).map(Some)
    }
}

/// Converts wire text to `&str`. Dante names are ASCII; anything that is not
/// UTF-8 is rejected rather than guessed at.
pub fn text(bytes: &[u8]) -> Result<&str, Error> {
    core::str::from_utf8(bytes).map_err(|_| Error::BadText)
}

/// Writes a packet into a fixed buffer: a fixed part of known size, then a
/// heap that grows at the end for strings and other pointed-to objects.
///
/// Offsets are packet offsets, which is also what Dante pointers hold. All
/// writes are bounds-checked against the buffer and against `u16` (pointers and
/// the length field are 16-bit).
pub struct Writer<'a> {
    buf: &'a mut [u8],
    len: usize,
}

impl<'a> Writer<'a> {
    /// Starts a packet whose fixed part is `fixed_len` bytes, zeroed.
    pub fn new(buf: &'a mut [u8], fixed_len: usize) -> Result<Self, Error> {
        let mut writer = Writer { buf, len: 0 };
        writer.grow_to(fixed_len)?;
        Ok(writer)
    }

    /// Current packet length.
    #[inline]
    pub fn len(&self) -> usize {
        self.len
    }

    /// Whether nothing has been written yet.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    fn limit(&self) -> usize {
        self.buf.len().min(usize::from(u16::MAX))
    }

    fn grow_to(&mut self, new_len: usize) -> Result<(), Error> {
        if new_len > self.limit() {
            return Err(Error::NoSpace);
        }
        if new_len > self.len {
            self.buf[self.len..new_len].fill(0);
        }
        self.len = new_len;
        Ok(())
    }

    /// Shrinks the packet back to `len` (to undo a partly written object).
    pub fn truncate(&mut self, len: usize) {
        if len < self.len {
            self.len = len;
        }
    }

    /// Writes a byte inside the packet written so far.
    pub fn put_u8(&mut self, offset: usize, value: u8) -> Result<(), Error> {
        if offset >= self.len {
            return Err(Error::NoSpace);
        }
        self.buf[offset] = value;
        Ok(())
    }

    /// Writes a big-endian `u16` inside the packet written so far.
    pub fn put_u16(&mut self, offset: usize, value: u16) -> Result<(), Error> {
        self.put_bytes(offset, &value.to_be_bytes())
    }

    /// Writes a big-endian `u32` inside the packet written so far.
    pub fn put_u32(&mut self, offset: usize, value: u32) -> Result<(), Error> {
        self.put_bytes(offset, &value.to_be_bytes())
    }

    /// Copies `bytes` to `offset` inside the packet written so far.
    pub fn put_bytes(&mut self, offset: usize, bytes: &[u8]) -> Result<(), Error> {
        let end = offset.checked_add(bytes.len()).ok_or(Error::NoSpace)?;
        if end > self.len {
            return Err(Error::NoSpace);
        }
        self.buf[offset..end].copy_from_slice(bytes);
        Ok(())
    }

    /// Reserves `size` zeroed bytes at the end, starting on a multiple of
    /// `align` (a power of two), and returns their offset.
    pub fn reserve(&mut self, size: usize, align: usize) -> Result<u16, Error> {
        debug_assert!(align.is_power_of_two());
        let start = self
            .len
            .checked_add(align - 1)
            .map(|v| v & !(align - 1))
            .ok_or(Error::NoSpace)?;
        let end = start.checked_add(size).ok_or(Error::NoSpace)?;
        self.grow_to(end)?;
        // `start <= end <= limit <= u16::MAX`, so this cannot truncate.
        Ok(start as u16)
    }

    /// Appends a NUL-terminated string on a multiple of `align` and returns
    /// its offset. Strings containing NUL are refused.
    pub fn string(&mut self, text: &[u8], align: usize) -> Result<u16, Error> {
        if text.contains(&0) {
            return Err(Error::BadText);
        }
        let size = text.len().checked_add(1).ok_or(Error::NoSpace)?;
        let start = self.reserve(size, align)?;
        let start_usize = usize::from(start);
        self.buf[start_usize..start_usize + text.len()].copy_from_slice(text);
        Ok(start)
    }

    /// Writes the length field (offset 2) and returns the packet length.
    pub fn finish(mut self) -> Result<usize, Error> {
        let len = self.len;
        // `len <= u16::MAX` by construction.
        self.put_u16(2, len as u16)?;
        Ok(len)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_are_checked() {
        let data = [0x12, 0x34, 0x56];
        assert_eq!(u16_at(&data, 0), Some(0x1234));
        assert_eq!(u16_at(&data, 2), None);
        assert_eq!(u16_at(&data, usize::MAX), None);
        assert_eq!(u32_at(&data, 0), None);
    }

    #[test]
    fn strings_follow_pointers() {
        let data = b"\0\0\0\0ab\0cd";
        assert_eq!(c_string(data, 4, 4), Ok(&b"ab"[..]));
        assert_eq!(c_string(data, 4, 5), Err(Error::BadPointer));
        assert_eq!(c_string(data, 7, 4), Err(Error::Unterminated));
        assert_eq!(c_string(data, 40, 4), Err(Error::BadPointer));
        assert_eq!(optional_c_string(data, 0, 4), Ok(None));
    }

    #[test]
    fn writer_aligns_and_bounds() {
        let mut buf = [0xAAu8; 16];
        let mut w = Writer::new(&mut buf, 10).unwrap();
        assert_eq!(w.string(b"x", 2), Ok(10));
        assert_eq!(w.reserve(4, 4), Ok(12));
        assert_eq!(w.reserve(1, 1), Err(Error::NoSpace));
        assert_eq!(w.string(b"a\0b", 1), Err(Error::BadText));
        assert_eq!(w.finish(), Ok(16));
        assert_eq!(&buf[..4], &[0, 0, 0, 16]);
        assert_eq!(&buf[10..12], b"x\0");
    }
}
