//! Flow control on UDP 4455: a receiver asks a transmitter for a unicast flow
//! (0x0100), changes its channels (0x0102) and stops it (0x0101).
//!
//! Layouts are in `docs/protocol-facts.md` section 4. The header has the same
//! shape as ARC's ([`Header`]); the protocol id field holds the revision
//! 0x1102, and the declared length must equal the datagram length.
//!
//! Parsers follow pointers rather than fixed positions (a RedNet places the
//! flow-parameter block differently from netaudio's builder) and do not
//! require netaudio's alignment. Encoders write netaudio's layout.

use crate::arc::status::is_success;
pub use crate::arc::Header;
use crate::wire::{self, u16_at, u32_at, Writer};
use crate::Error;

/// UDP port of flow control.
pub const PORT: u16 = 4455;
/// The revision (header offset 0).
pub const REVISION: u16 = 0x1102;
/// Largest flow-control datagram.
pub const MAX_PACKET: usize = 1400;

/// Opcodes.
pub mod opcode {
    /// Allocate a flow.
    pub const ALLOCATE: u16 = 0x0100;
    /// Stop a flow.
    pub const STOP: u16 = 0x0101;
    /// Change a flow's channels.
    pub const REMAP: u16 = 0x0102;
}

/// Result codes.
pub mod status {
    /// Success.
    pub const SUCCESS: u16 = 0x0001;
    /// Unsupported revision.
    pub const UNSUPPORTED_REVISION: u16 = 0x0100;
    /// Unknown flow.
    pub const UNKNOWN_FLOW: u16 = 0x0102;
    /// Stale generation.
    pub const STALE_GENERATION: u16 = 0x0103;
    /// No slot names a channel.
    pub const NO_CHANNEL: u16 = 0x0301;
    /// Slot count does not match the flow.
    pub const SLOT_COUNT_MISMATCH: u16 = 0x0312;
    /// Invalid destination.
    pub const INVALID_DESTINATION: u16 = 0x0321;
    /// Resource unavailable.
    pub const RESOURCE_UNAVAILABLE: u16 = 0x03F0;
    /// Not in netaudio: Dante Via's answer to a receiver its access control
    /// does not allow (`docs/protocol-facts.md` section 4, "Dante Via's
    /// access control").
    pub const ACCESS_DENIED: u16 = 0x0341;
    /// Success with a warning: a slot named an unknown channel.
    pub const UNKNOWN_CHANNEL: u16 = 0x8301;
}

/// Address family value of IPv4 in an endpoint descriptor.
pub const FAMILY_IPV4: u8 = 2;
const ENDPOINT_LEN: usize = 8;
const BLOCK_LEN: usize = 20;
const STOP_LEN: usize = 16;
const REMAP_REPLY_LEN: usize = 22;

/// Parses a flow-control header. The datagram must be exactly the declared
/// length and at most [`MAX_PACKET`] bytes.
pub fn parse_header(datagram: &[u8]) -> Result<Header, Error> {
    if datagram.len() > MAX_PACKET {
        return Err(Error::BadLength);
    }
    let (header, packet) = Header::parse(datagram)?;
    if packet.len() != datagram.len() {
        return Err(Error::BadLength);
    }
    Ok(header)
}

fn request_of(datagram: &[u8], opcode: u16) -> Result<Header, Error> {
    let header = parse_header(datagram)?;
    if header.opcode != opcode {
        return Err(Error::WrongKind);
    }
    if !header.is_request() {
        return Err(Error::WrongDirection);
    }
    Ok(header)
}

fn reply_of(datagram: &[u8], opcode: u16) -> Result<Header, Error> {
    let header = parse_header(datagram)?;
    if header.opcode != opcode {
        return Err(Error::WrongKind);
    }
    if header.is_request() {
        return Err(Error::WrongDirection);
    }
    Ok(header)
}

fn start(buf: &mut [u8], header: Header, fixed_len: usize) -> Result<Writer<'_>, Error> {
    let mut w = Writer::new(buf, fixed_len)?;
    w.put_u16(0, header.protocol)?;
    w.put_u16(4, header.sequence)?;
    w.put_u16(6, header.opcode)?;
    w.put_u16(8, header.status)?;
    Ok(w)
}

fn request_header(sequence: u16, opcode: u16) -> Header {
    Header {
        protocol: REVISION,
        sequence,
        opcode,
        status: 0,
    }
}

/// Builds a header-only reply (failures, and a stop's success).
pub fn encode_status(buf: &mut [u8], request: &Header, status: u16) -> Result<usize, Error> {
    start(buf, request.reply(status), crate::arc::HEADER_LEN)?.finish()
}

/// Iterator over a list of big-endian `u16`.
fn words(bytes: &[u8]) -> impl Iterator<Item = u16> + '_ {
    bytes
        .chunks_exact(2)
        .map(|w| u16::from_be_bytes([w[0], w[1]]))
}

/// Where the transmitter sends the media.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Endpoint {
    /// Address family ([`FAMILY_IPV4`]).
    pub family: u8,
    /// UDP port.
    pub port: u16,
    /// IPv4 address.
    pub address: [u8; 4],
}

impl Endpoint {
    /// An IPv4 endpoint.
    pub fn ipv4(address: [u8; 4], port: u16) -> Self {
        Endpoint {
            family: FAMILY_IPV4,
            port,
            address,
        }
    }

    /// Whether a transmitter can send to it: IPv4, a port, and a unicast
    /// address (netaudio answers 0x0321 otherwise).
    pub fn is_unicast_ipv4(&self) -> bool {
        let a = self.address;
        self.family == FAMILY_IPV4
            && self.port != 0
            && a != [0, 0, 0, 0]
            && a != [255, 255, 255, 255]
            && !(224..=239).contains(&a[0])
    }

    fn parse(packet: &[u8], pointer: u16, minimum: usize) -> Result<Self, Error> {
        let at = usize::from(pointer);
        if at < minimum {
            return Err(Error::BadPointer);
        }
        let d = packet.get(at..at + ENDPOINT_LEN).ok_or(Error::BadPointer)?;
        if usize::from(d[0]) < ENDPOINT_LEN {
            return Err(Error::BadLength);
        }
        Ok(Endpoint {
            family: d[1],
            port: u16::from_be_bytes([d[2], d[3]]),
            address: [d[4], d[5], d[6], d[7]],
        })
    }

    fn write(&self, w: &mut Writer<'_>) -> Result<u16, Error> {
        let at = w.reserve(ENDPOINT_LEN, 8)?;
        let at_usize = usize::from(at);
        w.put_u8(at_usize, ENDPOINT_LEN as u8)?;
        w.put_u8(at_usize + 1, self.family)?;
        w.put_u16(at_usize + 2, self.port)?;
        w.put_bytes(at_usize + 4, &self.address)?;
        Ok(at)
    }
}

// ---------------------------------------------------------------------------
// 0x0100 allocate

/// A parsed 0x0100 allocate request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AllocateRequest<'a> {
    /// The header.
    pub header: Header,
    /// The receiver's host name.
    pub host_name: &'a str,
    /// The receiver's name for the flow.
    pub flow_name: &'a str,
    /// Sample rate in Hz.
    pub sample_rate: u32,
    /// Bits per sample.
    pub bits: u32,
    /// Frames per packet the receiver asks for.
    pub frames_per_packet: u16,
    endpoint_pointers: &'a [u8],
    slots: &'a [u8],
    packet: &'a [u8],
}

impl<'a> AllocateRequest<'a> {
    /// Parses and validates a 0x0100 request, following its pointers.
    pub fn parse(datagram: &'a [u8]) -> Result<Self, Error> {
        let header = request_of(datagram, opcode::ALLOCATE)?;
        let packet = datagram;
        let interfaces = usize::from(u16_at(packet, 20).ok_or(Error::Truncated)?);
        let slot_count = usize::from(u16_at(packet, 22).ok_or(Error::Truncated)?);
        if interfaces == 0 || slot_count == 0 {
            return Err(Error::BadCount);
        }
        // `interfaces` and `slot_count` are at most 65535, so this cannot overflow.
        let fixed_end = 26 + 2 * (interfaces + slot_count);
        if packet.len() < fixed_end {
            return Err(Error::Truncated);
        }
        let slots_at = 24 + 2 * interfaces;
        let block = usize::from(u16_at(packet, fixed_end - 2).ok_or(Error::Truncated)?);
        if block < fixed_end {
            return Err(Error::BadPointer);
        }
        let block_bytes = packet.get(block..block + 8).ok_or(Error::BadPointer)?;
        if usize::from(block_bytes[0]) * 2 < 8 {
            return Err(Error::BadLength);
        }
        let request = AllocateRequest {
            header,
            host_name: wire::text(wire::c_string(
                packet,
                u16_at(packet, 10).ok_or(Error::Truncated)?,
                fixed_end,
            )?)?,
            flow_name: wire::text(wire::c_string(
                packet,
                u16::from_be_bytes([block_bytes[6], block_bytes[7]]),
                fixed_end,
            )?)?,
            sample_rate: u32_at(packet, 12).ok_or(Error::Truncated)?,
            bits: u32_at(packet, 16).ok_or(Error::Truncated)?,
            frames_per_packet: u16::from_be_bytes([block_bytes[4], block_bytes[5]]),
            endpoint_pointers: &packet[24..slots_at],
            slots: &packet[slots_at..fixed_end - 2],
            packet,
        };
        for pointer in words(request.endpoint_pointers) {
            Endpoint::parse(packet, pointer, fixed_end)?;
        }
        Ok(request)
    }

    fn fixed_end(&self) -> usize {
        26 + self.endpoint_pointers.len() + self.slots.len()
    }

    /// Number of interfaces (endpoints).
    pub fn interface_count(&self) -> usize {
        self.endpoint_pointers.len() / 2
    }

    /// Where to send the media, one per interface.
    pub fn endpoints(&self) -> impl Iterator<Item = Endpoint> + '_ {
        let minimum = self.fixed_end();
        words(self.endpoint_pointers)
            .filter_map(move |pointer| Endpoint::parse(self.packet, pointer, minimum).ok())
    }

    /// Number of slots in the flow.
    pub fn slot_count(&self) -> usize {
        self.slots.len() / 2
    }

    /// The transmit channel for each slot (0 = empty).
    pub fn slots(&self) -> impl Iterator<Item = u16> + 'a {
        words(self.slots)
    }
}

/// What a receiver asks for in a 0x0100 request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Allocate<'s> {
    /// Sequence number.
    pub sequence: u16,
    /// The receiver's host name.
    pub host_name: &'s str,
    /// The receiver's name for the flow.
    pub flow_name: &'s str,
    /// Sample rate in Hz.
    pub sample_rate: u32,
    /// Bits per sample.
    pub bits: u32,
    /// Frames per packet.
    pub frames_per_packet: u16,
    /// The transmit channel for each slot (0 = empty).
    pub slots: &'s [u16],
    /// Where to send the media, one per interface.
    pub endpoints: &'s [Endpoint],
}

impl Allocate<'_> {
    /// Builds the request in netaudio's layout: the fixed part, the
    /// flow-parameter block, the host name, the flow name, the endpoints.
    pub fn encode(&self, buf: &mut [u8]) -> Result<usize, Error> {
        let interfaces = u16::try_from(self.endpoints.len()).map_err(|_| Error::BadCount)?;
        let slot_count = u16::try_from(self.slots.len()).map_err(|_| Error::BadCount)?;
        if interfaces == 0 || slot_count == 0 {
            return Err(Error::BadCount);
        }
        let fixed_end = 26 + 2 * (self.endpoints.len() + self.slots.len());
        let mut w = start(
            buf,
            request_header(self.sequence, opcode::ALLOCATE),
            fixed_end,
        )?;
        w.put_u32(12, self.sample_rate)?;
        w.put_u32(16, self.bits)?;
        w.put_u16(20, interfaces)?;
        w.put_u16(22, slot_count)?;
        let slots_at = 24 + 2 * self.endpoints.len();
        for (i, &slot) in self.slots.iter().enumerate() {
            w.put_u16(slots_at + 2 * i, slot)?;
        }
        let block = w.reserve(BLOCK_LEN, 2)?;
        let block_usize = usize::from(block);
        w.put_u16(fixed_end - 2, block)?;
        w.put_u8(block_usize, (BLOCK_LEN / 2) as u8)?;
        w.put_u16(block_usize + 2, 2)?;
        w.put_u16(block_usize + 4, self.frames_per_packet)?;
        let host = w.string(self.host_name.as_bytes(), 1)?;
        w.put_u16(10, host)?;
        let flow = w.string(self.flow_name.as_bytes(), 1)?;
        w.put_u16(block_usize + 6, flow)?;
        for (i, endpoint) in self.endpoints.iter().enumerate() {
            let at = endpoint.write(&mut w)?;
            w.put_u16(24 + 2 * i, at)?;
        }
        w.finish()
    }
}

/// A parsed reply to 0x0100.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AllocateReply<'a> {
    /// The header; its status says whether the flow was allocated.
    pub header: Header,
    /// Flow id and generation, present on success.
    pub handle: Option<(u16, u32)>,
    outcomes: &'a [u8],
}

impl<'a> AllocateReply<'a> {
    /// Parses a reply to 0x0100. Failure replies are header-only.
    pub fn parse(datagram: &'a [u8]) -> Result<Self, Error> {
        let header = reply_of(datagram, opcode::ALLOCATE)?;
        if !is_success(header.status) {
            return Ok(AllocateReply {
                header,
                handle: None,
                outcomes: &[],
            });
        }
        let flow_id = u16_at(datagram, 10).ok_or(Error::Truncated)?;
        let generation = u32_at(datagram, 12).ok_or(Error::Truncated)?;
        let outcomes = match u16_at(datagram, 16) {
            None => &[][..],
            Some(count) => {
                let end = 18 + 2 * usize::from(count);
                datagram.get(18..end).ok_or(Error::Truncated)?
            }
        };
        Ok(AllocateReply {
            header,
            handle: Some((flow_id, generation)),
            outcomes,
        })
    }

    /// One outcome per interface.
    pub fn outcomes(&self) -> impl Iterator<Item = u16> + 'a {
        words(self.outcomes)
    }
}

/// Builds a successful reply to 0x0100: flow id, generation and one outcome
/// per interface. `status` is [`status::SUCCESS`] or a qualified success.
pub fn encode_allocate_reply(
    buf: &mut [u8],
    request: &Header,
    status: u16,
    flow_id: u16,
    generation: u32,
    outcomes: &[u16],
) -> Result<usize, Error> {
    let count = u16::try_from(outcomes.len()).map_err(|_| Error::BadCount)?;
    if !is_success(status) {
        return Err(Error::BadValue);
    }
    // Outcomes, a 2-byte extension pointer (0: none) and 2 zero bytes: the
    // 24 bytes netaudio sends for one interface.
    let mut w = start(buf, request.reply(status), 22 + 2 * outcomes.len())?;
    w.put_u16(10, flow_id)?;
    w.put_u32(12, generation)?;
    w.put_u16(16, count)?;
    for (i, &outcome) in outcomes.iter().enumerate() {
        w.put_u16(18 + 2 * i, outcome)?;
    }
    w.finish()
}

// ---------------------------------------------------------------------------
// 0x0101 stop and 0x0102 remap

/// A parsed 0x0101 stop request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StopRequest {
    /// The header.
    pub header: Header,
    /// Flow id.
    pub flow_id: u16,
    /// Generation.
    pub generation: u32,
}

impl StopRequest {
    /// Parses a stop request (exactly 16 bytes).
    pub fn parse(datagram: &[u8]) -> Result<Self, Error> {
        let header = request_of(datagram, opcode::STOP)?;
        if datagram.len() != STOP_LEN {
            return Err(Error::BadLength);
        }
        Ok(StopRequest {
            header,
            flow_id: u16_at(datagram, 10).ok_or(Error::Truncated)?,
            generation: u32_at(datagram, 12).ok_or(Error::Truncated)?,
        })
    }

    /// Builds a stop request.
    pub fn encode(
        buf: &mut [u8],
        sequence: u16,
        flow_id: u16,
        generation: u32,
    ) -> Result<usize, Error> {
        let mut w = start(buf, request_header(sequence, opcode::STOP), STOP_LEN)?;
        w.put_u16(10, flow_id)?;
        w.put_u32(12, generation)?;
        w.finish()
    }
}

/// A parsed 0x0102 remap request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RemapRequest<'a> {
    /// The header.
    pub header: Header,
    /// Flow id.
    pub flow_id: u16,
    /// Generation.
    pub generation: u32,
    slots: &'a [u8],
}

impl<'a> RemapRequest<'a> {
    /// Parses a remap request (exactly `18 + 2n` bytes).
    pub fn parse(datagram: &'a [u8]) -> Result<Self, Error> {
        let header = request_of(datagram, opcode::REMAP)?;
        let count = usize::from(u16_at(datagram, 16).ok_or(Error::Truncated)?);
        if datagram.len() != 18 + 2 * count {
            return Err(Error::BadLength);
        }
        Ok(RemapRequest {
            header,
            flow_id: u16_at(datagram, 10).ok_or(Error::Truncated)?,
            generation: u32_at(datagram, 12).ok_or(Error::Truncated)?,
            slots: &datagram[18..],
        })
    }

    /// Number of slots.
    pub fn slot_count(&self) -> usize {
        self.slots.len() / 2
    }

    /// The new transmit channel for each slot (0 = empty).
    pub fn slots(&self) -> impl Iterator<Item = u16> + 'a {
        words(self.slots)
    }

    /// Builds a remap request.
    pub fn encode(
        buf: &mut [u8],
        sequence: u16,
        flow_id: u16,
        generation: u32,
        slots: &[u16],
    ) -> Result<usize, Error> {
        let count = u16::try_from(slots.len()).map_err(|_| Error::BadCount)?;
        let mut w = start(
            buf,
            request_header(sequence, opcode::REMAP),
            18 + 2 * slots.len(),
        )?;
        w.put_u16(10, flow_id)?;
        w.put_u32(12, generation)?;
        w.put_u16(16, count)?;
        for (i, &slot) in slots.iter().enumerate() {
            w.put_u16(18 + 2 * i, slot)?;
        }
        w.finish()
    }
}

/// A parsed reply to 0x0102.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RemapReply {
    /// The header.
    pub header: Header,
    /// Flow id and generation, present on success.
    pub handle: Option<(u16, u32)>,
}

impl RemapReply {
    /// Parses a reply to 0x0102. Failure replies are header-only.
    pub fn parse(datagram: &[u8]) -> Result<Self, Error> {
        let header = reply_of(datagram, opcode::REMAP)?;
        let handle = if is_success(header.status) {
            Some((
                u16_at(datagram, 10).ok_or(Error::Truncated)?,
                u32_at(datagram, 12).ok_or(Error::Truncated)?,
            ))
        } else {
            None
        };
        Ok(RemapReply { header, handle })
    }

    /// Builds a successful reply to 0x0102 (22 bytes).
    pub fn encode(
        buf: &mut [u8],
        request: &Header,
        status: u16,
        flow_id: u16,
        generation: u32,
    ) -> Result<usize, Error> {
        if !is_success(status) {
            return Err(Error::BadValue);
        }
        let mut w = start(buf, request.reply(status), REMAP_REPLY_LEN)?;
        w.put_u16(10, flow_id)?;
        w.put_u32(12, generation)?;
        w.finish()
    }
}

/// Parses a reply to 0x0101 (header-only); returns its header.
pub fn parse_stop_reply(datagram: &[u8]) -> Result<Header, Error> {
    reply_of(datagram, opcode::STOP)
}

#[cfg(test)]
mod tests;
