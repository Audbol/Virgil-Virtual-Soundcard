//! Media packets: a 9-byte header and interleaved big-endian PCM, unicast to
//! the port the receiver chose in flow control. See `docs/protocol-facts.md`
//! section 5.
//!
//! The receiver sends [`KEEPALIVE`] (or an empty datagram) back to the
//! transmitter's port; it must keep doing so even while it drops late
//! packets.
//!
//! # Sample convention
//!
//! The `i32` side of the converters holds left-justified samples: full scale
//! is the full `i32` range, and 16/24-bit wire samples are the top 16/24 bits.
//! That is the usual meaning of "32-bit samples" and needs no sign extension.
//! (To be checked against Virgil's engine before the swap in M6.)

use crate::wire::u32_at;
use crate::Error;

/// Size of the media header.
pub const HEADER_LEN: usize = 9;
/// First byte of a media packet.
pub const DISCRIMINATOR: u8 = 2;
/// The reverse keepalive a receiver sends.
pub const KEEPALIVE: &[u8; 10] = b"KEEPALIVE\0";
/// Largest IPv4 UDP payload.
pub const MAX_DATAGRAM: usize = 65_507;

/// The reverse keepalive released Virgil 0.8.7 sends [vcap].
pub const VIRGIL_KEEPALIVE: &[u8; 2] = &[0x13, 0x37];

/// The reverse keepalive Dante Virtual Soundcard sends: `KEEPALIVE` without
/// the NUL, every 250 ms [cap].
pub const DVS_KEEPALIVE: &[u8; 9] = b"KEEPALIVE";

/// Whether a datagram is a reverse keepalive: `KEEPALIVE\0` or empty [na],
/// Dante Virtual Soundcard's `KEEPALIVE` [cap] or Virgil's two bytes [vcap].
pub fn is_keepalive(datagram: &[u8]) -> bool {
    datagram.is_empty()
        || datagram == KEEPALIVE
        || datagram == DVS_KEEPALIVE
        || datagram == VIRGIL_KEEPALIVE
}

/// The media header: the media time of the packet's first frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MediaHeader {
    /// Seconds of PTP time.
    pub seconds: u32,
    /// Sample index within that second (`< sample rate`).
    pub sample: u32,
}

impl MediaHeader {
    /// The header for media time `frame` (samples since the PTP epoch).
    /// `None` if the rate is 0 or the seconds do not fit 32 bits.
    pub fn from_frame(frame: u64, sample_rate: u32) -> Option<Self> {
        if sample_rate == 0 {
            return None;
        }
        let rate = u64::from(sample_rate);
        Some(MediaHeader {
            seconds: u32::try_from(frame / rate).ok()?,
            // `frame % rate < rate <= u32::MAX`.
            sample: (frame % rate) as u32,
        })
    }

    /// Media time in samples, or `None` if `sample` is not below the rate.
    pub fn frame(&self, sample_rate: u32) -> Option<u64> {
        (self.sample < sample_rate)
            .then(|| u64::from(self.seconds) * u64::from(sample_rate) + u64::from(self.sample))
    }

    /// Writes the 9-byte header to the start of `buf`.
    pub fn write(&self, buf: &mut [u8]) -> Result<usize, Error> {
        let out = buf.get_mut(..HEADER_LEN).ok_or(Error::NoSpace)?;
        out[0] = DISCRIMINATOR;
        out[1..5].copy_from_slice(&self.seconds.to_be_bytes());
        out[5..9].copy_from_slice(&self.sample.to_be_bytes());
        Ok(HEADER_LEN)
    }
}

/// Parses a media packet into its header and PCM payload. The payload is not
/// empty; check it holds whole frames with [`frames`].
pub fn parse(datagram: &[u8]) -> Result<(MediaHeader, &[u8]), Error> {
    if datagram.len() < HEADER_LEN {
        return Err(Error::Truncated);
    }
    if datagram[0] != DISCRIMINATOR {
        return Err(Error::WrongKind);
    }
    if datagram.len() > MAX_DATAGRAM || datagram.len() == HEADER_LEN {
        return Err(Error::BadLength);
    }
    let header = MediaHeader {
        seconds: u32_at(datagram, 1).ok_or(Error::Truncated)?,
        sample: u32_at(datagram, 5).ok_or(Error::Truncated)?,
    };
    Ok((header, &datagram[HEADER_LEN..]))
}

/// Number of whole frames in a payload of `channels` channels, or
/// [`Error::BadLength`] if it holds a partial frame.
pub fn frames(payload: &[u8], encoding: Encoding, channels: usize) -> Result<usize, Error> {
    let frame = encoding
        .bytes()
        .checked_mul(channels)
        .ok_or(Error::BadValue)?;
    if frame == 0 || payload.len() % frame != 0 {
        return Err(Error::BadLength);
    }
    Ok(payload.len() / frame)
}

/// PCM sample width on the wire.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoding {
    /// 16-bit.
    Pcm16,
    /// 24-bit.
    Pcm24,
    /// 32-bit.
    Pcm32,
}

impl Encoding {
    /// From bits per sample.
    pub fn from_bits(bits: u32) -> Option<Self> {
        match bits {
            16 => Some(Encoding::Pcm16),
            24 => Some(Encoding::Pcm24),
            32 => Some(Encoding::Pcm32),
            _ => None,
        }
    }

    /// Bytes per sample.
    pub fn bytes(self) -> usize {
        match self {
            Encoding::Pcm16 => 2,
            Encoding::Pcm24 => 3,
            Encoding::Pcm32 => 4,
        }
    }

    /// Bits per sample.
    pub fn bits(self) -> u32 {
        8 * self.bytes() as u32
    }
}

/// Converts samples to wire bytes. Converts as many as fit in both slices
/// and returns that number of samples.
pub fn encode_samples(encoding: Encoding, src: &[i32], dst: &mut [u8]) -> usize {
    match encoding {
        Encoding::Pcm16 => encode16(src, dst),
        Encoding::Pcm24 => encode24(src, dst),
        Encoding::Pcm32 => encode32(src, dst),
    }
}

/// Converts wire bytes to samples. Converts as many as fit in both slices
/// and returns that number of samples.
pub fn decode_samples(encoding: Encoding, src: &[u8], dst: &mut [i32]) -> usize {
    match encoding {
        Encoding::Pcm16 => decode16(src, dst),
        Encoding::Pcm24 => decode24(src, dst),
        Encoding::Pcm32 => decode32(src, dst),
    }
}

// The loops below are written so that the compiler sees fixed-size chunks
// and no bounds checks inside them; it vectorises them. Keep them that way
// and measure with `cargo bench -p dante-proto` after any change.

/// i32 → 24-bit big-endian (the top 24 bits).
#[inline]
pub fn encode24(src: &[i32], dst: &mut [u8]) -> usize {
    let n = src.len().min(dst.len() / 3);
    for (s, d) in src[..n].iter().zip(dst[..3 * n].chunks_exact_mut(3)) {
        let b = s.to_be_bytes();
        d.copy_from_slice(&b[..3]);
    }
    n
}

/// 24-bit big-endian → i32 (left-justified).
#[inline]
pub fn decode24(src: &[u8], dst: &mut [i32]) -> usize {
    let n = dst.len().min(src.len() / 3);
    for (d, s) in dst[..n].iter_mut().zip(src[..3 * n].chunks_exact(3)) {
        *d = i32::from_be_bytes([s[0], s[1], s[2], 0]);
    }
    n
}

/// i32 → 16-bit big-endian (the top 16 bits).
#[inline]
pub fn encode16(src: &[i32], dst: &mut [u8]) -> usize {
    let n = src.len().min(dst.len() / 2);
    for (s, d) in src[..n].iter().zip(dst[..2 * n].chunks_exact_mut(2)) {
        let b = s.to_be_bytes();
        d.copy_from_slice(&b[..2]);
    }
    n
}

/// 16-bit big-endian → i32 (left-justified).
#[inline]
pub fn decode16(src: &[u8], dst: &mut [i32]) -> usize {
    let n = dst.len().min(src.len() / 2);
    for (d, s) in dst[..n].iter_mut().zip(src[..2 * n].chunks_exact(2)) {
        *d = i32::from_be_bytes([s[0], s[1], 0, 0]);
    }
    n
}

/// i32 → 32-bit big-endian.
#[inline]
pub fn encode32(src: &[i32], dst: &mut [u8]) -> usize {
    let n = src.len().min(dst.len() / 4);
    for (s, d) in src[..n].iter().zip(dst[..4 * n].chunks_exact_mut(4)) {
        d.copy_from_slice(&s.to_be_bytes());
    }
    n
}

/// 32-bit big-endian → i32.
#[inline]
pub fn decode32(src: &[u8], dst: &mut [i32]) -> usize {
    let n = dst.len().min(src.len() / 4);
    for (d, s) in dst[..n].iter_mut().zip(src[..4 * n].chunks_exact(4)) {
        *d = i32::from_be_bytes([s[0], s[1], s[2], s[3]]);
    }
    n
}

#[cfg(test)]
mod tests;
