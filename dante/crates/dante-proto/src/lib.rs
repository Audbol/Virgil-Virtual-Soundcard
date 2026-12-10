//! Sans-IO Dante protocol core.
//!
//! Pure functions over byte slices: parse and build discovery records, ARC
//! requests/responses, flow-control messages and media packets. No sockets,
//! clocks, threads or heap allocation on the audio path.
//!
//! Every protocol constant used here must be listed in `docs/protocol-facts.md`
//! with its source. See `PROVENANCE.md` before writing code.
//!
//! Parsers return views that borrow the packet; encoders write into a buffer
//! the caller owns and return the packet length. Nothing here allocates.
#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

extern crate alloc;

pub mod arc;
pub mod conmon;
pub mod control;
pub mod discovery;
pub mod dns;
pub mod external_clock;
pub mod flow;
pub mod mdns;
pub mod media;
pub mod ptp;
pub mod receive;
pub mod routes;
pub mod transmit;
pub mod wire;

#[cfg(test)]
pub(crate) mod testutil {

    /// The Virgil 0.8.7 mDNS captures (PROVENANCE.md source 6).
    pub const BROWSE: &[u8] =
        include_bytes!("../../../captures/virgil-0.8.7/virgil-0.8.7-mdns-browse.pcap");
    pub const SUBSCRIBE: &[u8] =
        include_bytes!("../../../captures/virgil-0.8.7/virgil-0.8.7-mdns-4ch.pcap");

    /// The M3 control probe of a 4 x 4 Virgil 0.8.7.
    pub const CONTROL_4CH: &[u8] =
        include_bytes!("../../../captures/virgil-0.8.7/virgil-0.8.7-m3-control-4ch.pcap");

    /// Flow control between two 64-channel Virgil 0.8.7.
    pub const FLOWS_64CH: &[u8] =
        include_bytes!("../../../captures/virgil-0.8.7/virgil-0.8.7-control-64ch.pcap");

    /// Two 2-channel Virgil 0.8.7 exchanging media (cut to 200 packets).
    pub const MEDIA_2CH: &[u8] =
        include_bytes!("../../../captures/virgil-0.8.7/virgil-0.8.7-m4-media-2ch.pcap");

    /// UDP payloads to or from port 5353 in a pcap file with Ethernet framing.
    pub fn mdns_payloads(pcap: &[u8]) -> Vec<&[u8]> {
        udp_payloads(pcap, crate::dns::PORT)
    }

    /// UDP payloads to or from `port` in a pcap file with Ethernet framing.
    pub fn udp_payloads(pcap: &[u8], port: u16) -> Vec<&[u8]> {
        let le32 = |at: usize| u32::from_le_bytes(pcap[at..at + 4].try_into().unwrap());
        assert_eq!(le32(0), 0xA1B2_C3D4);
        assert_eq!(le32(20), 1, "Ethernet link type");
        let mut out = Vec::new();
        let mut pos = 24;
        while pos + 16 <= pcap.len() {
            let len = le32(pos + 8) as usize;
            let frame = &pcap[pos + 16..pos + 16 + len];
            pos += 16 + len;
            if frame[12..14] != [0x08, 0x00] || frame[23] != 17 {
                continue;
            }
            let udp = 14 + usize::from(frame[14] & 0x0F) * 4;
            let ports = [
                u16::from_be_bytes([frame[udp], frame[udp + 1]]),
                u16::from_be_bytes([frame[udp + 2], frame[udp + 3]]),
            ];
            if ports.contains(&port) {
                out.push(&frame[udp + 8..]);
            }
        }
        out
    }
    /// Runs `parse` on damaged copies of a valid packet: every prefix (with
    /// and without the length field fixed up) and every single-byte change
    /// to a few interesting values. The parsers must not panic on any of
    /// them; the fuzz targets go much further.
    pub fn torture(packet: &[u8], parse: impl Fn(&[u8])) {
        let mut copy = packet.to_vec();
        for len in 0..=packet.len() {
            parse(&packet[..len]);
            if len >= 4 {
                let mut prefix = packet[..len].to_vec();
                prefix[2..4].copy_from_slice(&(len as u16).to_be_bytes());
                parse(&prefix);
            }
        }
        for i in 0..packet.len() {
            let old = copy[i];
            for value in [0x00, 0x01, 0x02, 0x7F, 0x80, 0xFF, old ^ 0x01, old ^ 0x20] {
                copy[i] = value;
                parse(&copy);
            }
            copy[i] = old;
        }
    }
}

/// Why a packet could not be parsed or built.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// The packet is shorter than a field it must contain.
    Truncated,
    /// The declared length does not fit the datagram, or a fixed size is wrong.
    BadLength,
    /// The packet is of another kind (protocol id, opcode, discriminator).
    WrongKind,
    /// The packet is a request where a response was expected, or the reverse.
    WrongDirection,
    /// A count or capacity is outside what the format allows.
    BadCount,
    /// A pointer is 0 where a value is required, outside the packet, or into a
    /// fixed part of it.
    BadPointer,
    /// A string has no NUL terminator.
    Unterminated,
    /// Text is not valid UTF-8, or contains a NUL where it would be written.
    BadText,
    /// Records are out of order or numbered wrongly.
    BadSequence,
    /// The output buffer (or the 16-bit length field) is too small.
    NoSpace,
    /// A value cannot be represented on the wire.
    BadValue,
}

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Error::Truncated => "packet is truncated",
            Error::BadLength => "declared length does not match the packet",
            Error::WrongKind => "packet is of another kind",
            Error::WrongDirection => "request and response confused",
            Error::BadCount => "count out of range",
            Error::BadPointer => "pointer out of range",
            Error::Unterminated => "string is not terminated",
            Error::BadText => "text is not valid",
            Error::BadSequence => "records out of order",
            Error::NoSpace => "output buffer too small",
            Error::BadValue => "value does not fit the wire format",
        })
    }
}
