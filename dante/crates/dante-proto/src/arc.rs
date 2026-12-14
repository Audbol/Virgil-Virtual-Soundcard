//! ARC: routing-control requests and responses on UDP 4440.
//!
//! Layouts are in `docs/protocol-facts.md` section 3. Every packet starts with
//! a 10-byte header; string and descriptor pointers are packet offsets.
//!
//! Parsers are lenient where the facts show real devices vary (alignment,
//! bytes after a name, the older page form) and strict about bounds. Encoders
//! write the form netaudio's responder writes.

use crate::wire::{self, u16_at, u32_at, Writer};
use crate::Error;

/// UDP port of ARC.
pub const PORT: u16 = 4440;
/// Size of the header every ARC packet starts with.
pub const HEADER_LEN: usize = 10;
/// Largest control packet netaudio sends; a good size for response buffers.
pub const MAX_PACKET: usize = 1400;

/// Protocol ids (header offset 0).
pub mod protocol {
    /// The default ARC protocol id.
    pub const ARC: u16 = 0x27FF;
    /// Other ARC protocol ids seen on the wire.
    pub const ARC_2729: u16 = 0x2729;
    /// Other ARC protocol ids seen on the wire.
    pub const ARC_2801: u16 = 0x2801;
    /// "Modern" ARC ids; requests with these are answered with the same id.
    pub const ARC_2809: u16 = 0x2809;
    /// See [`ARC_2809`].
    pub const ARC_280C: u16 = 0x280C;
    /// See [`ARC_2809`].
    pub const ARC_280F: u16 = 0x280F;
    /// Protocol id from which the 0x1000 flow counts are present.
    pub const FLOW_COUNTS_FROM: u16 = 0x2600;
}

/// Opcodes (header offset 6).
pub mod opcode {
    /// Channel counts and capabilities.
    pub const CHANNEL_COUNTS: u16 = 0x1000;
    /// Set the device name.
    pub const SET_DEVICE_NAME: u16 = 0x1001;
    /// Device name.
    pub const DEVICE_NAME: u16 = 0x1002;
    /// Device info: model and display strings.
    pub const DEVICE_INFO: u16 = 0x1003;
    /// Property read (device settings).
    pub const PROPERTIES: u16 = 0x1100;
    /// Set device settings (latency).
    pub const SET_PROPERTIES: u16 = 0x1101;
    /// Property directory.
    pub const PROPERTY_DIRECTORY: u16 = 0x1102;
    /// Set a transmit channel's name.
    pub const SET_TX_NAME: u16 = 0x2013;
    /// Transmit flows, paged.
    pub const TX_FLOWS: u16 = 0x2200;
    /// Make a multicast transmit flow (protocol 0x2729 family).
    pub const CREATE_TX_FLOW: u16 = 0x2201;
    /// Delete a multicast transmit flow (protocol 0x2729 family).
    pub const DELETE_TX_FLOW: u16 = 0x2202;
    /// Set a receive channel's name.
    pub const SET_RX_NAME: u16 = 0x3001;
    /// Receive flows, paged.
    pub const RX_FLOWS: u16 = 0x3200;
    /// Transmit channels, paged.
    pub const TX_CHANNELS: u16 = 0x2000;
    /// Transmit friendly names, paged.
    pub const TX_NAMES: u16 = 0x2010;
    /// Receive channels, paged.
    pub const RX_CHANNELS: u16 = 0x3000;
    /// Subscribe receive channels.
    pub const SUBSCRIBE: u16 = 0x3010;
    /// Clear a receive channel's subscription.
    pub const CLEAR_RECEIVER: u16 = 0x3014;
}

/// Result codes (header offset 8). A request carries [`REQUEST`].
pub mod status {
    /// The value in a request.
    pub const REQUEST: u16 = 0x0000;
    /// Success.
    pub const SUCCESS: u16 = 0x0001;
    /// Success; more pages follow.
    pub const MORE_PAGES: u16 = 0x8112;
    /// Success with a warning: a route named an unknown receiver.
    pub const UNKNOWN_RECEIVER: u16 = 0x8101;
    /// Unsupported protocol revision.
    pub const UNSUPPORTED_REVISION: u16 = 0x0010;
    /// Request too short.
    pub const TOO_SHORT: u16 = 0x0022;
    /// Request too long.
    pub const TOO_LONG: u16 = 0x0023;
    /// Frontend unavailable (unknown opcode).
    pub const FRONTEND_UNAVAILABLE: u16 = 0x0030;
    /// Bit that marks success with a qualifier.
    pub const QUALIFIED_SUCCESS: u16 = 0x8000;

    /// Whether a response status means success (plain or qualified).
    pub fn is_success(status: u16) -> bool {
        status == SUCCESS || status & QUALIFIED_SUCCESS != 0
    }
}

/// Most receive records in one page.
pub const RX_PER_PAGE: u8 = 16;
/// Most transmit records in one page.
pub const TX_PER_PAGE: u8 = 32;

const TABLE_START: usize = 12;
const TX_RECORD: usize = 8;
const RX_RECORD: usize = 20;
const NAME_RECORD: usize = 6;
/// Bytes netaudio reserves per slot in a 0x2010 table.
const NAME_SLOT: usize = 8;
const COUNTS_RESPONSE_LEN: usize = 56;
const DESCRIPTOR_LEN: usize = 16;

/// The 10-byte header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    /// Protocol id.
    pub protocol: u16,
    /// Sequence number, echoed in the response.
    pub sequence: u16,
    /// Opcode.
    pub opcode: u16,
    /// 0 in a request, the result code in a response.
    pub status: u16,
}

impl Header {
    /// Parses the header and returns the packet cut to its declared length.
    ///
    /// Bytes after the declared length are ignored, as netaudio's responder
    /// does; a declared length beyond the datagram is an error.
    pub fn parse(datagram: &[u8]) -> Result<(Header, &[u8]), Error> {
        if datagram.len() < HEADER_LEN {
            return Err(Error::Truncated);
        }
        let declared = usize::from(u16_at(datagram, 2).ok_or(Error::Truncated)?);
        if declared < HEADER_LEN || declared > datagram.len() {
            return Err(Error::BadLength);
        }
        let packet = &datagram[..declared];
        let header = Header {
            protocol: u16_at(packet, 0).ok_or(Error::Truncated)?,
            sequence: u16_at(packet, 4).ok_or(Error::Truncated)?,
            opcode: u16_at(packet, 6).ok_or(Error::Truncated)?,
            status: u16_at(packet, 8).ok_or(Error::Truncated)?,
        };
        Ok((header, packet))
    }

    /// Whether this is a request (status 0).
    pub fn is_request(&self) -> bool {
        self.status == status::REQUEST
    }

    /// The header of the response to this request.
    pub fn reply(&self, status: u16) -> Header {
        Header { status, ..*self }
    }

    fn write(&self, w: &mut Writer<'_>) -> Result<(), Error> {
        w.put_u16(0, self.protocol)?;
        w.put_u16(4, self.sequence)?;
        w.put_u16(6, self.opcode)?;
        w.put_u16(8, self.status)
    }

    fn start<'b>(&self, buf: &'b mut [u8], fixed_len: usize) -> Result<Writer<'b>, Error> {
        let mut w = Writer::new(buf, fixed_len)?;
        self.write(&mut w)?;
        Ok(w)
    }
}

fn response_of(datagram: &[u8], opcode: u16) -> Result<(Header, &[u8]), Error> {
    let (header, packet) = Header::parse(datagram)?;
    if header.opcode != opcode {
        return Err(Error::WrongKind);
    }
    if header.is_request() {
        return Err(Error::WrongDirection);
    }
    if !status::is_success(header.status) {
        return Err(Error::WrongKind);
    }
    Ok((header, packet))
}

/// Builds a header-only packet: a request without parameters (0x1000,
/// 0x1002) or a response that carries only a status.
pub fn encode_header(buf: &mut [u8], header: Header) -> Result<usize, Error> {
    header.start(buf, HEADER_LEN)?.finish()
}

// ---------------------------------------------------------------------------
// Range requests (0x2000, 0x2010, 0x3000)

/// A request that selects channels by ranges.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RangeRequest<'a> {
    /// The header.
    pub header: Header,
    ranges: &'a [u8],
}

impl<'a> RangeRequest<'a> {
    /// Parses a range request. The length must be exactly `12 + 4 × n`.
    pub fn parse(datagram: &'a [u8]) -> Result<Self, Error> {
        let (header, packet) = Header::parse(datagram)?;
        if !header.is_request() {
            return Err(Error::WrongDirection);
        }
        let count = usize::from(*packet.get(11).ok_or(Error::Truncated)?);
        let end = TABLE_START + 4 * count;
        if packet.len() != end {
            return Err(Error::BadLength);
        }
        Ok(RangeRequest {
            header,
            ranges: &packet[TABLE_START..end],
        })
    }

    /// Number of ranges.
    pub fn len(&self) -> usize {
        self.ranges.len() / 4
    }

    /// Whether the request has no ranges.
    pub fn is_empty(&self) -> bool {
        self.ranges.is_empty()
    }

    /// The ranges as sent: (first channel, last channel).
    pub fn ranges(&self) -> impl Iterator<Item = (u16, u16)> + 'a {
        self.ranges.chunks_exact(4).map(|r| {
            (
                u16::from_be_bytes([r[0], r[1]]),
                u16::from_be_bytes([r[2], r[3]]),
            )
        })
    }

    /// The first range, if any.
    pub fn first(&self) -> Option<(u16, u16)> {
        self.ranges().next()
    }
}

/// Builds a range request.
pub fn encode_range_request(
    buf: &mut [u8],
    protocol: u16,
    sequence: u16,
    opcode: u16,
    ranges: &[(u16, u16)],
) -> Result<usize, Error> {
    let count = u8::try_from(ranges.len()).map_err(|_| Error::BadCount)?;
    let header = Header {
        protocol,
        sequence,
        opcode,
        status: status::REQUEST,
    };
    let mut w = header.start(buf, TABLE_START + 4 * ranges.len())?;
    w.put_u8(11, count)?;
    for (i, &(first, last)) in ranges.iter().enumerate() {
        w.put_u16(TABLE_START + 4 * i, first)?;
        w.put_u16(TABLE_START + 4 * i + 2, last)?;
    }
    w.finish()
}

/// Resolves a requested range against a channel count, as netaudio's
/// responder does: last = 0 or beyond the count means "to the end"; first = 0
/// selects only `last`. Returns the inclusive range, or `None` if empty.
pub fn resolve_range(first: u16, last: u16, count: u16) -> Option<(u16, u16)> {
    let (first, last) = if first == 0 {
        if last == 0 || last > count {
            return None;
        }
        (last, last)
    } else if last == 0 || last > count {
        (first, count)
    } else {
        (first, last)
    };
    (first <= last).then_some((first, last))
}

// ---------------------------------------------------------------------------
// 0x1000 channel counts

/// The response to 0x1000.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ChannelCounts {
    /// Capability word (bit 0x1000: newer transmit-flow requests).
    pub capabilities: u16,
    /// Transmit channels.
    pub tx: u16,
    /// Receive channels.
    pub rx: u16,
    /// Channel slots per transmit flow.
    pub tx_flow_slots: u16,
    /// Channel slots per receive flow.
    pub rx_flow_slots: u16,
    /// Transmit flows (0 when the protocol id is below 0x2600).
    pub tx_flows: u16,
    /// Receive flows (same).
    pub rx_flows: u16,
    /// Network interfaces (same).
    pub interfaces: u16,
}

impl ChannelCounts {
    /// Parses a 0x1000 response. At least 16 bytes are required; fields
    /// beyond the packet read as 0.
    pub fn parse(datagram: &[u8]) -> Result<(Header, ChannelCounts), Error> {
        let (header, packet) = response_of(datagram, opcode::CHANNEL_COUNTS)?;
        if packet.len() < 16 {
            return Err(Error::Truncated);
        }
        let at = |offset| u16_at(packet, offset).unwrap_or(0);
        let newer = |offset| {
            if header.protocol >= protocol::FLOW_COUNTS_FROM {
                at(offset)
            } else {
                0
            }
        };
        Ok((
            header,
            ChannelCounts {
                capabilities: at(10),
                tx: at(12),
                rx: at(14),
                tx_flow_slots: at(18),
                rx_flow_slots: at(20),
                tx_flows: newer(22),
                rx_flows: newer(24),
                interfaces: newer(30),
            },
        ))
    }

    /// Builds the 56-byte response to `request`.
    pub fn encode(&self, buf: &mut [u8], request: &Header) -> Result<usize, Error> {
        let header = Header {
            opcode: opcode::CHANNEL_COUNTS,
            ..request.reply(status::SUCCESS)
        };
        let mut w = header.start(buf, COUNTS_RESPONSE_LEN)?;
        for (offset, value) in [
            (10, self.capabilities),
            (12, self.tx),
            (14, self.rx),
            (18, self.tx_flow_slots),
            (20, self.rx_flow_slots),
            (22, self.tx_flows),
            (24, self.rx_flows),
            (30, self.interfaces),
        ] {
            w.put_u16(offset, value)?;
        }
        w.finish()
    }
}

// ---------------------------------------------------------------------------
// 0x1002 device name

/// Parses a 0x1002 response: the name at offset 10, NUL-terminated. Bytes
/// after the NUL are ignored.
pub fn parse_device_name(datagram: &[u8]) -> Result<(Header, &str), Error> {
    let (header, packet) = response_of(datagram, opcode::DEVICE_NAME)?;
    let name = wire::c_string(packet, HEADER_LEN as u16, HEADER_LEN)?;
    Ok((header, wire::text(name)?))
}

/// Builds the 0x1002 response to `request`.
pub fn encode_device_name(buf: &mut [u8], request: &Header, name: &str) -> Result<usize, Error> {
    let header = Header {
        opcode: opcode::DEVICE_NAME,
        ..request.reply(status::SUCCESS)
    };
    let mut w = header.start(buf, HEADER_LEN)?;
    w.string(name.as_bytes(), 1)?;
    w.finish()
}

// ---------------------------------------------------------------------------
// Format descriptors

/// Sample format written into page descriptors.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Format {
    /// Sample rate in Hz.
    pub sample_rate: u32,
    /// Bits per sample (16, 24 or 32).
    pub bits: u16,
}

/// A format descriptor in a page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FormatDescriptor<'a> {
    /// Sample rate in Hz.
    pub sample_rate: u32,
    encodings: &'a [u8],
    /// The extension's preferred encoding, when there is an extension.
    pub preferred_encoding: Option<u16>,
}

impl<'a> FormatDescriptor<'a> {
    fn parse(packet: &'a [u8], pointer: u16, minimum: usize) -> Result<Self, Error> {
        let start = usize::from(pointer);
        if start < minimum {
            return Err(Error::BadPointer);
        }
        let d = packet.get(start..).ok_or(Error::BadPointer)?;
        if d.len() < 8 {
            return Err(Error::Truncated);
        }
        let capacity = usize::from(d[4]);
        let count = usize::from(d[5]);
        if count > capacity {
            return Err(Error::BadCount);
        }
        let extension = 6 + 2 * capacity;
        let preferred_encoding = if capacity == 0 {
            None
        } else {
            if d.len() < extension + 8 {
                return Err(Error::Truncated);
            }
            u16_at(d, extension + 2)
        };
        Ok(FormatDescriptor {
            sample_rate: u32_at(d, 0).ok_or(Error::Truncated)?,
            encodings: &d[6..6 + 2 * count],
            preferred_encoding,
        })
    }

    /// The encodings listed (bits per sample).
    pub fn encodings(&self) -> impl Iterator<Item = u16> + 'a {
        self.encodings
            .chunks_exact(2)
            .map(|e| u16::from_be_bytes([e[0], e[1]]))
    }

    /// The encoding in use: the preferred one, else the first listed.
    pub fn encoding(&self) -> Option<u16> {
        self.preferred_encoding.or_else(|| self.encodings().next())
    }
}

fn write_descriptor(w: &mut Writer<'_>, format: Format) -> Result<u16, Error> {
    let at = w.reserve(DESCRIPTOR_LEN, 4)?;
    let at_usize = usize::from(at);
    w.put_u32(at_usize, format.sample_rate)?;
    w.put_u8(at_usize + 4, 1)?;
    w.put_u8(at_usize + 5, 1)?;
    w.put_u16(at_usize + 6, format.bits)?;
    w.put_u16(at_usize + 10, format.bits)?;
    Ok(at)
}

fn optional_descriptor(
    packet: &[u8],
    pointer: u16,
    minimum: usize,
) -> Result<Option<FormatDescriptor<'_>>, Error> {
    if pointer == 0 {
        Ok(None)
    } else {
        FormatDescriptor::parse(packet, pointer, minimum).map(Some)
    }
}

fn optional_text(packet: &[u8], pointer: u16, minimum: usize) -> Result<Option<&str>, Error> {
    match wire::optional_c_string(packet, pointer, minimum)? {
        Some(bytes) => wire::text(bytes).map(Some),
        None => Ok(None),
    }
}

fn required_text(packet: &[u8], pointer: u16, minimum: usize) -> Result<&str, Error> {
    wire::text(wire::c_string(packet, pointer, minimum)?)
}

// ---------------------------------------------------------------------------
// 0x2000 transmit channels

/// One transmit channel of a page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TxChannel<'a> {
    /// Channel number, 1-based.
    pub number: u16,
    /// Flags.
    pub flags: u16,
    /// Format, if the record points at one.
    pub format: Option<FormatDescriptor<'a>>,
    /// Channel name, if the record points at one.
    pub name: Option<&'a str>,
}

/// A 0x2000 response.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TxChannelsPage<'a> {
    /// The header.
    pub header: Header,
    /// Record slots in the table (0 for the older form).
    pub capacity: u8,
    count: u8,
    older_form: bool,
    packet: &'a [u8],
}

impl<'a> TxChannelsPage<'a> {
    /// Parses and validates a 0x2000 response, in either form.
    pub fn parse(datagram: &'a [u8]) -> Result<Self, Error> {
        let (header, packet) = response_of(datagram, opcode::TX_CHANNELS)?;
        let capacity = *packet.get(10).ok_or(Error::Truncated)?;
        let count = *packet.get(11).ok_or(Error::Truncated)?;
        let page = if capacity == 0 && count == 0 {
            // Older form: records until a zero channel number.
            let mut n = 0u8;
            while n < TX_PER_PAGE {
                let at = TABLE_START + TX_RECORD * usize::from(n);
                match u16_at(packet, at) {
                    None | Some(0) => break,
                    Some(_) if packet.len() < at + TX_RECORD => return Err(Error::Truncated),
                    Some(_) => n += 1,
                }
            }
            TxChannelsPage {
                header,
                capacity: 0,
                count: n,
                older_form: true,
                packet,
            }
        } else {
            if capacity > TX_PER_PAGE || count > capacity {
                return Err(Error::BadCount);
            }
            if packet.len() < TABLE_START + TX_RECORD * usize::from(capacity) {
                return Err(Error::Truncated);
            }
            TxChannelsPage {
                header,
                capacity,
                count,
                older_form: false,
                packet,
            }
        };
        let mut previous = 0;
        for i in 0..usize::from(page.count) {
            let channel = page.record(i)?;
            if channel.number <= previous {
                return Err(Error::BadSequence);
            }
            if page.older_form && channel.name.is_none() {
                return Err(Error::BadPointer);
            }
            previous = channel.number;
        }
        Ok(page)
    }

    fn heap_start(&self) -> usize {
        let slots = if self.older_form {
            self.count
        } else {
            self.capacity
        };
        TABLE_START + TX_RECORD * usize::from(slots)
    }

    fn record(&self, i: usize) -> Result<TxChannel<'a>, Error> {
        let at = TABLE_START + TX_RECORD * i;
        let r = self
            .packet
            .get(at..at + TX_RECORD)
            .ok_or(Error::Truncated)?;
        let field = |o| u16::from_be_bytes([r[o], r[o + 1]]);
        let minimum = self.heap_start();
        Ok(TxChannel {
            number: field(0),
            flags: field(2),
            format: optional_descriptor(self.packet, field(4), minimum)?,
            name: optional_text(self.packet, field(6), minimum)?,
        })
    }

    /// Whether the device has more channels after this page.
    pub fn more(&self) -> bool {
        self.header.status == status::MORE_PAGES
    }

    /// Whether the page uses the older form (no table size).
    pub fn is_older_form(&self) -> bool {
        self.older_form
    }

    /// Number of channels in the page.
    pub fn len(&self) -> usize {
        usize::from(self.count)
    }

    /// Whether the page has no channels.
    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// The channel at index `i` of the page.
    pub fn get(&self, i: usize) -> Option<TxChannel<'a>> {
        if i < self.len() {
            self.record(i).ok()
        } else {
            None
        }
    }

    /// The channels of the page.
    pub fn iter(&self) -> impl Iterator<Item = TxChannel<'a>> + '_ {
        (0..self.len()).filter_map(move |i| self.get(i))
    }
}

/// Builds a 0x2000 response: a table of `capacity` slots, one shared format
/// descriptor, then the names. Push records in channel order.
pub struct TxChannelsPageWriter<'b> {
    w: Writer<'b>,
    capacity: u8,
    count: u8,
    descriptor: u16,
}

impl<'b> TxChannelsPageWriter<'b> {
    /// Starts the response to `request`.
    pub fn new(
        buf: &'b mut [u8],
        request: &Header,
        capacity: u8,
        format: Format,
    ) -> Result<Self, Error> {
        if capacity > TX_PER_PAGE {
            return Err(Error::BadCount);
        }
        let header = Header {
            opcode: opcode::TX_CHANNELS,
            ..request.reply(status::SUCCESS)
        };
        let mut w = header.start(buf, TABLE_START + TX_RECORD * usize::from(capacity))?;
        w.put_u8(10, capacity)?;
        // An empty page carries no descriptor: one at offset 12 would read as
        // the first record of the older page form.
        let descriptor = if capacity == 0 {
            0
        } else {
            write_descriptor(&mut w, format)?
        };
        Ok(TxChannelsPageWriter {
            w,
            capacity,
            count: 0,
            descriptor,
        })
    }

    /// Adds a channel. [`Error::BadCount`] when the table is full,
    /// [`Error::NoSpace`] when the name does not fit (nothing is written then).
    pub fn push(&mut self, number: u16, flags: u16, name: &str) -> Result<(), Error> {
        if self.count >= self.capacity {
            return Err(Error::BadCount);
        }
        let mark = self.w.len();
        let name = match self.w.string(name.as_bytes(), 2) {
            Ok(at) => at,
            Err(e) => {
                self.w.truncate(mark);
                return Err(e);
            }
        };
        let row = TABLE_START + TX_RECORD * usize::from(self.count);
        self.w.put_u16(row, number)?;
        self.w.put_u16(row + 2, flags)?;
        self.w.put_u16(row + 4, self.descriptor)?;
        self.w.put_u16(row + 6, name)?;
        self.count += 1;
        self.w.put_u8(11, self.count)
    }

    /// Finishes the page; `more` says whether further channels were selected.
    pub fn finish(mut self, more: bool) -> Result<usize, Error> {
        if more {
            self.w.put_u16(8, status::MORE_PAGES)?;
        }
        self.w.finish()
    }
}

// ---------------------------------------------------------------------------
// 0x3000 receive channels

/// One receive channel of a page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RxChannel<'a> {
    /// Channel number, 1-based.
    pub number: u16,
    /// Flags (0x0008 can subscribe to self; 0x0400 rename prohibited).
    pub flags: u16,
    /// Format, if the record points at one.
    pub format: Option<FormatDescriptor<'a>>,
    /// Subscribed transmit channel, if subscribed.
    pub tx_channel: Option<&'a str>,
    /// Subscribed transmit device, if subscribed.
    pub tx_device: Option<&'a str>,
    /// This channel's name.
    pub name: &'a str,
    /// Interfaces the subscription is available on.
    pub available_interfaces: u8,
    /// Interfaces the subscription is active on.
    pub asserted_interfaces: u8,
    /// Subscription status code.
    pub subscription_status: u16,
}

/// Flag: the channel may subscribe to its own device.
pub const RX_FLAG_CAN_SUBSCRIBE_SELF: u16 = 0x0008;
/// Flag: the channel cannot be renamed.
pub const RX_FLAG_RENAME_PROHIBITED: u16 = 0x0400;

/// A 0x3000 response.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RxChannelsPage<'a> {
    /// The header.
    pub header: Header,
    /// Record slots in the table.
    pub capacity: u8,
    count: u8,
    packet: &'a [u8],
}

impl<'a> RxChannelsPage<'a> {
    /// Parses and validates a 0x3000 response.
    pub fn parse(datagram: &'a [u8]) -> Result<Self, Error> {
        let (header, packet) = response_of(datagram, opcode::RX_CHANNELS)?;
        let capacity = *packet.get(10).ok_or(Error::Truncated)?;
        let count = *packet.get(11).ok_or(Error::Truncated)?;
        // Any capacity whose table fits is accepted: [`RX_PER_PAGE`] is the
        // most our writer puts in a page, not a limit on other devices.
        if count > capacity {
            return Err(Error::BadCount);
        }
        if packet.len() < TABLE_START + RX_RECORD * usize::from(capacity) {
            return Err(Error::Truncated);
        }
        let page = RxChannelsPage {
            header,
            capacity,
            count,
            packet,
        };
        let mut previous = 0;
        for i in 0..usize::from(count) {
            let channel = page.record(i)?;
            if channel.number <= previous {
                return Err(Error::BadSequence);
            }
            previous = channel.number;
        }
        Ok(page)
    }

    fn record(&self, i: usize) -> Result<RxChannel<'a>, Error> {
        let at = TABLE_START + RX_RECORD * i;
        let r = self
            .packet
            .get(at..at + RX_RECORD)
            .ok_or(Error::Truncated)?;
        let field = |o| u16::from_be_bytes([r[o], r[o + 1]]);
        let minimum = TABLE_START + RX_RECORD * usize::from(self.capacity);
        Ok(RxChannel {
            number: field(0),
            flags: field(2),
            format: optional_descriptor(self.packet, field(4), minimum)?,
            tx_channel: optional_text(self.packet, field(6), minimum)?,
            tx_device: optional_text(self.packet, field(8), minimum)?,
            name: required_text(self.packet, field(10), minimum)?,
            available_interfaces: r[12],
            asserted_interfaces: r[13],
            subscription_status: field(14),
        })
    }

    /// Whether the device has more channels after this page.
    pub fn more(&self) -> bool {
        self.header.status == status::MORE_PAGES
    }

    /// Number of channels in the page.
    pub fn len(&self) -> usize {
        usize::from(self.count)
    }

    /// Whether the page has no channels.
    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// The channel at index `i` of the page.
    pub fn get(&self, i: usize) -> Option<RxChannel<'a>> {
        if i < self.len() {
            self.record(i).ok()
        } else {
            None
        }
    }

    /// The channels of the page.
    pub fn iter(&self) -> impl Iterator<Item = RxChannel<'a>> + '_ {
        (0..self.len()).filter_map(move |i| self.get(i))
    }
}

/// What a 0x3000 record says about one receive channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RxRecord<'s> {
    /// Channel number, 1-based.
    pub number: u16,
    /// Flags.
    pub flags: u16,
    /// Subscription: (transmit channel, transmit device), or `None`.
    pub subscription: Option<(&'s str, &'s str)>,
    /// This channel's name.
    pub name: &'s str,
    /// Interfaces the subscription is available on.
    pub available_interfaces: u8,
    /// Interfaces the subscription is active on.
    pub asserted_interfaces: u8,
    /// Subscription status code.
    pub subscription_status: u16,
}

/// Builds a 0x3000 response: a table of `capacity` slots, one shared format
/// descriptor, then the strings. Push records in channel order.
pub struct RxChannelsPageWriter<'b> {
    w: Writer<'b>,
    capacity: u8,
    count: u8,
    descriptor: u16,
}

impl<'b> RxChannelsPageWriter<'b> {
    /// Starts the response to `request`.
    pub fn new(
        buf: &'b mut [u8],
        request: &Header,
        capacity: u8,
        format: Format,
    ) -> Result<Self, Error> {
        if capacity > RX_PER_PAGE {
            return Err(Error::BadCount);
        }
        let header = Header {
            opcode: opcode::RX_CHANNELS,
            ..request.reply(status::SUCCESS)
        };
        let mut w = header.start(buf, TABLE_START + RX_RECORD * usize::from(capacity))?;
        w.put_u8(10, capacity)?;
        let descriptor = write_descriptor(&mut w, format)?;
        Ok(RxChannelsPageWriter {
            w,
            capacity,
            count: 0,
            descriptor,
        })
    }

    /// Adds a channel. [`Error::BadCount`] when the table is full,
    /// [`Error::NoSpace`] when the strings do not fit (nothing is written then).
    pub fn push(&mut self, record: &RxRecord<'_>) -> Result<(), Error> {
        if self.count >= self.capacity {
            return Err(Error::BadCount);
        }
        let mark = self.w.len();
        let strings = (|| -> Result<(u16, u16, u16), Error> {
            let (channel, device) = match record.subscription {
                Some((channel, device)) => (
                    self.w.string(channel.as_bytes(), 2)?,
                    self.w.string(device.as_bytes(), 2)?,
                ),
                None => (0, 0),
            };
            Ok((channel, device, self.w.string(record.name.as_bytes(), 2)?))
        })();
        let (tx_channel, tx_device, name) = match strings {
            Ok(pointers) => pointers,
            Err(e) => {
                self.w.truncate(mark);
                return Err(e);
            }
        };
        let row = TABLE_START + RX_RECORD * usize::from(self.count);
        self.w.put_u16(row, record.number)?;
        self.w.put_u16(row + 2, record.flags)?;
        self.w.put_u16(row + 4, self.descriptor)?;
        self.w.put_u16(row + 6, tx_channel)?;
        self.w.put_u16(row + 8, tx_device)?;
        self.w.put_u16(row + 10, name)?;
        self.w.put_u8(row + 12, record.available_interfaces)?;
        self.w.put_u8(row + 13, record.asserted_interfaces)?;
        self.w.put_u16(row + 14, record.subscription_status)?;
        self.count += 1;
        self.w.put_u8(11, self.count)
    }

    /// Finishes the page; `more` says whether further channels were selected.
    pub fn finish(mut self, more: bool) -> Result<usize, Error> {
        if more {
            self.w.put_u16(8, status::MORE_PAGES)?;
        }
        self.w.finish()
    }
}

// ---------------------------------------------------------------------------
// 0x2010 transmit friendly names

/// A 0x2010 response.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TxNamesPage<'a> {
    /// The header.
    pub header: Header,
    /// Record slots in the table (0 for the older form).
    pub capacity: u8,
    count: u8,
    heap_start: usize,
    packet: &'a [u8],
}

impl<'a> TxNamesPage<'a> {
    /// Parses and validates a 0x2010 response, in either form.
    pub fn parse(datagram: &'a [u8]) -> Result<Self, Error> {
        let (header, packet) = response_of(datagram, opcode::TX_NAMES)?;
        let capacity = *packet.get(10).ok_or(Error::Truncated)?;
        let count = *packet.get(11).ok_or(Error::Truncated)?;
        let (count, heap_start) = if capacity == 0 && count == 0 {
            // Older form: the first name pointer marks the end of the records.
            match u16_at(packet, TABLE_START + 2) {
                None | Some(0) => (0, packet.len()),
                Some(_) => {
                    let first =
                        usize::from(u16_at(packet, TABLE_START + 4).ok_or(Error::Truncated)?);
                    let bytes = first.checked_sub(TABLE_START).ok_or(Error::BadPointer)?;
                    if bytes == 0 || bytes % NAME_RECORD != 0 {
                        return Err(Error::BadPointer);
                    }
                    let n = bytes / NAME_RECORD;
                    if n > usize::from(TX_PER_PAGE) {
                        return Err(Error::BadCount);
                    }
                    // `n <= 32` fits in u8.
                    (n as u8, first)
                }
            }
        } else {
            if capacity > TX_PER_PAGE || count > capacity {
                return Err(Error::BadCount);
            }
            (count, TABLE_START + NAME_RECORD * usize::from(count))
        };
        if packet.len() < heap_start {
            return Err(Error::Truncated);
        }
        let page = TxNamesPage {
            header,
            capacity,
            count,
            heap_start,
            packet,
        };
        for i in 0..usize::from(count) {
            let (number, _) = page.record(i)?;
            if number == 0 {
                return Err(Error::BadSequence);
            }
            for j in 0..i {
                if page.record(j)?.0 == number {
                    return Err(Error::BadSequence);
                }
            }
        }
        Ok(page)
    }

    fn record(&self, i: usize) -> Result<(u16, &'a str), Error> {
        let at = TABLE_START + NAME_RECORD * i;
        let r = self
            .packet
            .get(at..at + NAME_RECORD)
            .ok_or(Error::Truncated)?;
        let number = u16::from_be_bytes([r[2], r[3]]);
        let pointer = u16::from_be_bytes([r[4], r[5]]);
        Ok((
            number,
            required_text(self.packet, pointer, self.heap_start)?,
        ))
    }

    /// Whether the device has more channels after this page.
    pub fn more(&self) -> bool {
        self.header.status == status::MORE_PAGES
    }

    /// Number of names in the page.
    pub fn len(&self) -> usize {
        usize::from(self.count)
    }

    /// Whether the page has no names.
    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// The (channel number, friendly name) at index `i` of the page.
    pub fn get(&self, i: usize) -> Option<(u16, &'a str)> {
        if i < self.len() {
            self.record(i).ok()
        } else {
            None
        }
    }

    /// The (channel number, friendly name) pairs of the page.
    pub fn iter(&self) -> impl Iterator<Item = (u16, &'a str)> + '_ {
        (0..self.len()).filter_map(move |i| self.get(i))
    }
}

/// Builds a 0x2010 response: a table of `capacity × 8` bytes (as netaudio
/// reserves), records at a 6-byte stride inside it, then the names.
pub struct TxNamesPageWriter<'b> {
    w: Writer<'b>,
    capacity: u8,
    count: u8,
}

impl<'b> TxNamesPageWriter<'b> {
    /// Starts the response to `request`.
    pub fn new(buf: &'b mut [u8], request: &Header, capacity: u8) -> Result<Self, Error> {
        if capacity > TX_PER_PAGE {
            return Err(Error::BadCount);
        }
        let header = Header {
            opcode: opcode::TX_NAMES,
            ..request.reply(status::SUCCESS)
        };
        let mut w = header.start(buf, TABLE_START + NAME_SLOT * usize::from(capacity))?;
        w.put_u8(10, capacity)?;
        Ok(TxNamesPageWriter {
            w,
            capacity,
            count: 0,
        })
    }

    /// Adds a friendly name. [`Error::BadCount`] when the table is full,
    /// [`Error::NoSpace`] when the name does not fit (nothing is written then).
    pub fn push(&mut self, number: u16, name: &str) -> Result<(), Error> {
        if self.count >= self.capacity {
            return Err(Error::BadCount);
        }
        let mark = self.w.len();
        let pointer = match self.w.string(name.as_bytes(), 2) {
            Ok(at) => at,
            Err(e) => {
                self.w.truncate(mark);
                return Err(e);
            }
        };
        let row = TABLE_START + NAME_RECORD * usize::from(self.count);
        // Virgil writes the channel number at offset 0 too [vcap].
        self.w.put_u16(row, number)?;
        self.w.put_u16(row + 2, number)?;
        self.w.put_u16(row + 4, pointer)?;
        self.count += 1;
        self.w.put_u8(11, self.count)
    }

    /// Finishes the page; `more` says whether further channels were selected.
    pub fn finish(mut self, more: bool) -> Result<usize, Error> {
        if more {
            self.w.put_u16(8, status::MORE_PAGES)?;
        }
        self.w.finish()
    }
}

// ---------------------------------------------------------------------------
// 0x3010 subscribe

/// The capacity byte virgil-dante writes in a subscribe request, and so the
/// most routes one request carries (see `docs/protocol-facts.md`).
pub const SUBSCRIBE_CAPACITY: u8 = 2;
const SUBSCRIBE_RECORD: usize = 6;
/// Bytes reserved per slot before the names start.
const SUBSCRIBE_SLOT: usize = 20;

/// One route of a 0x3010 request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Route<'a> {
    /// Receive channel, 1-based.
    pub rx_channel: u16,
    /// The source as (transmit channel name, transmit device name), or `None`
    /// to clear the receive channel.
    pub source: Option<(&'a str, &'a str)>,
}

/// A 0x3010 request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SubscribeRequest<'a> {
    /// The header.
    pub header: Header,
    /// Record slots reserved in the table.
    pub capacity: u8,
    count: u8,
    packet: &'a [u8],
}

impl<'a> SubscribeRequest<'a> {
    /// Parses and validates a 0x3010 request.
    pub fn parse(datagram: &'a [u8]) -> Result<Self, Error> {
        let (header, packet) = Header::parse(datagram)?;
        if header.opcode != opcode::SUBSCRIBE {
            return Err(Error::WrongKind);
        }
        if !header.is_request() {
            return Err(Error::WrongDirection);
        }
        let capacity = *packet.get(10).ok_or(Error::Truncated)?;
        let count = *packet.get(11).ok_or(Error::Truncated)?;
        if count > capacity {
            return Err(Error::BadCount);
        }
        if packet.len() < Self::heap(capacity) {
            return Err(Error::Truncated);
        }
        let request = SubscribeRequest {
            header,
            capacity,
            count,
            packet,
        };
        for i in 0..usize::from(count) {
            request.route(i)?;
        }
        Ok(request)
    }

    fn heap(capacity: u8) -> usize {
        TABLE_START + SUBSCRIBE_SLOT * usize::from(capacity)
    }

    fn route(&self, i: usize) -> Result<Route<'a>, Error> {
        let row = TABLE_START + SUBSCRIBE_RECORD * i;
        let field = |at| u16_at(self.packet, row + at).ok_or(Error::Truncated);
        let rx_channel = field(0)?;
        let heap = Self::heap(self.capacity);
        let source = match (field(2)?, field(4)?) {
            (0, 0) => None,
            (0, _) | (_, 0) => return Err(Error::BadPointer),
            (channel, device) => {
                let channel = required_text(self.packet, channel, heap)?;
                let device = required_text(self.packet, device, heap)?;
                if channel.is_empty() || device.is_empty() {
                    return Err(Error::BadValue);
                }
                Some((channel, device))
            }
        };
        Ok(Route { rx_channel, source })
    }

    /// Number of routes.
    pub fn len(&self) -> usize {
        usize::from(self.count)
    }

    /// Whether the request has no routes.
    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// The route at `index`.
    pub fn get(&self, index: usize) -> Option<Route<'a>> {
        if index < self.len() {
            self.route(index).ok()
        } else {
            None
        }
    }

    /// The routes in order.
    pub fn iter(&self) -> impl Iterator<Item = Route<'a>> + '_ {
        (0..self.len()).filter_map(|i| self.get(i))
    }
}

/// Builds a 0x3010 request of one or two routes ([`SUBSCRIBE_CAPACITY`]).
/// Names are packed after the reserved table, as netaudio's client does.
pub fn encode_subscribe(
    buf: &mut [u8],
    protocol: u16,
    sequence: u16,
    routes: &[Route<'_>],
) -> Result<usize, Error> {
    if routes.is_empty() || routes.len() > usize::from(SUBSCRIBE_CAPACITY) {
        return Err(Error::BadCount);
    }
    let header = Header {
        protocol,
        sequence,
        opcode: opcode::SUBSCRIBE,
        status: status::REQUEST,
    };
    let mut w = header.start(buf, SubscribeRequest::heap(SUBSCRIBE_CAPACITY))?;
    w.put_u8(10, SUBSCRIBE_CAPACITY)?;
    // `routes.len() <= 2` was checked above.
    w.put_u8(11, routes.len() as u8)?;
    for (i, route) in routes.iter().enumerate() {
        if route.rx_channel == 0 {
            return Err(Error::BadValue);
        }
        let row = TABLE_START + SUBSCRIBE_RECORD * i;
        w.put_u16(row, route.rx_channel)?;
        if let Some((channel, device)) = route.source {
            if channel.is_empty() || device.is_empty() {
                return Err(Error::BadValue);
            }
            let channel = w.string(channel.as_bytes(), 1)?;
            let device = w.string(device.as_bytes(), 1)?;
            w.put_u16(row + 2, channel)?;
            w.put_u16(row + 4, device)?;
        }
    }
    w.finish()
}

pub mod flows;

#[cfg(test)]
mod tests;

// ---------------------------------------------------------------------------
// What a device answers besides the pages: 0x1000 in Virgil's form, 0x1001,
// 0x1003, 0x1100-0x1102, 0x2013 / 0x3001, 0x3014, 0x2200 / 0x3200.

fn request_of(datagram: &[u8], opcode: u16) -> Result<(Header, &[u8]), Error> {
    let (header, packet) = Header::parse(datagram)?;
    if header.opcode != opcode {
        return Err(Error::WrongKind);
    }
    if !header.is_request() {
        return Err(Error::WrongDirection);
    }
    Ok((header, packet))
}

/// Builds the 44-byte 0x1000 response released Virgil 0.8.7 sends, with its
/// values: 64 flows each way, `min(tx, 8)` slots per transmit flow, 8 per
/// receive flow, one interface (`docs/protocol-facts.md`, 0x1000).
pub fn encode_counts_as_virgil(
    buf: &mut [u8],
    request: &Header,
    tx: u16,
    rx: u16,
) -> Result<usize, Error> {
    let header = Header {
        opcode: opcode::CHANNEL_COUNTS,
        ..request.reply(status::SUCCESS)
    };
    let mut w = header.start(buf, 44)?;
    for (offset, value) in [
        (10, 0x0030),
        (12, tx),
        (14, rx),
        (16, 4),
        (18, tx.min(8)),
        (20, 8),
        (22, 64),
        (24, 64),
        (26, tx.saturating_add(rx)),
        (28, 1),
        (30, 1),
    ] {
        w.put_u16(offset, value)?;
    }
    w.finish()
}

/// Parses a 0x1001 request: the new name, or `None` (header only) to reset
/// the name to its default.
pub fn parse_set_device_name(datagram: &[u8]) -> Result<(Header, Option<&str>), Error> {
    let (header, packet) = request_of(datagram, opcode::SET_DEVICE_NAME)?;
    if packet.len() == HEADER_LEN {
        return Ok((header, None));
    }
    Ok((
        header,
        Some(required_text(packet, HEADER_LEN as u16, HEADER_LEN)?),
    ))
}

/// Builds a 0x1001 request.
pub fn encode_set_device_name(
    buf: &mut [u8],
    protocol: u16,
    sequence: u16,
    name: Option<&str>,
) -> Result<usize, Error> {
    let header = Header {
        protocol,
        sequence,
        opcode: opcode::SET_DEVICE_NAME,
        status: status::REQUEST,
    };
    let mut w = header.start(buf, HEADER_LEN)?;
    if let Some(name) = name {
        w.string(name.as_bytes(), 1)?;
    }
    w.finish()
}

/// What a 0x1003 response says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeviceInfo<'a> {
    /// Model code (Virgil: `Inferno-AoIP`).
    pub model_code: &'a str,
    /// Port string, if any (Virgil: `:705`).
    pub port: Option<&'a str>,
    /// Model name (Virgil: the device name).
    pub model_name: &'a str,
    /// Display name (Virgil: `Virgil-<device id>`).
    pub display_name: &'a str,
}

const DEVICE_INFO_FIXED: usize = 48;
/// Strings of a 0x1003 response start after the 18 bytes netaudio requires.
const DEVICE_INFO_STRINGS: usize = HEADER_LEN + 18;

/// Parses a 0x1003 response. A model and display pointer both 0 read as
/// empty names; a port pointer of 0 as no port.
pub fn parse_device_info(datagram: &[u8]) -> Result<(Header, DeviceInfo<'_>), Error> {
    let (header, packet) = response_of(datagram, opcode::DEVICE_INFO)?;
    if packet.len() < DEVICE_INFO_STRINGS {
        return Err(Error::Truncated);
    }
    let pointer = |at| u16_at(packet, at).ok_or(Error::Truncated);
    let text =
        |at| -> Result<&str, Error> { required_text(packet, pointer(at)?, DEVICE_INFO_STRINGS) };
    let (model_name, display_name) = if pointer(22)? == 0 && pointer(24)? == 0 {
        ("", "")
    } else {
        (text(22)?, text(24)?)
    };
    let port = match pointer(18)? {
        0 => None,
        _ => Some(text(18)?),
    };
    Ok((
        header,
        DeviceInfo {
            model_code: text(16)?,
            port,
            model_name,
            display_name,
        },
    ))
}

/// Builds the 0x1003 response to `request` in the layout Virgil sends.
pub fn encode_device_info(
    buf: &mut [u8],
    request: &Header,
    info: &DeviceInfo<'_>,
) -> Result<usize, Error> {
    let header = Header {
        opcode: opcode::DEVICE_INFO,
        ..request.reply(status::SUCCESS)
    };
    let mut w = header.start(buf, DEVICE_INFO_FIXED)?;
    w.put_u16(40, protocol::ARC_2729)?;
    w.put_u16(44, 0x1102)?;
    let model = w.string(info.model_name.as_bytes(), 1)?;
    let display = w.string(info.display_name.as_bytes(), 1)?;
    let code = w.string(info.model_code.as_bytes(), 1)?;
    if let Some(port) = info.port {
        let port = w.string(port.as_bytes(), 1)?;
        w.put_u16(18, port)?;
    }
    w.put_u16(16, code)?;
    w.put_u16(22, model)?;
    w.put_u16(24, display)?;
    w.put_u16(26, model)?;
    w.finish()
}

/// Property ids of 0x1100 (`docs/protocol-facts.md`).
pub mod property {
    /// Default frames per packet of a source.
    pub const DEFAULT_FPP: u16 = 0x0210;
    /// Unicast frames per packet.
    pub const UNICAST_FPP: u16 = 0x0211;
    /// Smallest frames per packet of a source.
    pub const MIN_FPP: u16 = 0x0213;
    /// Largest frames per packet of a source.
    pub const MAX_FPP: u16 = 0x0214;
    /// Receive frames per packet.
    pub const RX_FPP: u16 = 0x0310;
    /// Default latency, ns, 32-bit.
    pub const DEFAULT_LATENCY: u16 = 0x8204;
    /// Unicast (transmit) latency, ns, 32-bit.
    pub const UNICAST_LATENCY: u16 = 0x8205;
    /// Receive latency, ns, 32-bit.
    pub const RX_LATENCY: u16 = 0x8301;
    /// Largest latency a controller may set, ns, 32-bit.
    pub const MAX_LATENCY: u16 = 0x8302;
    /// Smallest latency a controller may set, ns, 32-bit.
    pub const MIN_LATENCY: u16 = 0x8306;
    /// Clock domain.
    pub const CLOCK_DOMAIN: u16 = 0x8021;
}

/// A property value in a 0x1100 response.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PropertyValue {
    /// Written in the row.
    Word(u16),
    /// Written in the heap; the row holds a pointer to it.
    Long(u32),
}

/// A 0x1100 request: a list of property ids.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PropertyRequest<'a> {
    /// The header.
    pub header: Header,
    ids: &'a [u8],
}

impl<'a> PropertyRequest<'a> {
    /// Parses a 0x1100 request. Its length must be exactly `12 + 2n`:
    /// [`Error::Truncated`] when shorter, [`Error::BadLength`] when longer.
    pub fn parse(datagram: &'a [u8]) -> Result<Self, Error> {
        let (header, packet) = request_of(datagram, opcode::PROPERTIES)?;
        let count = usize::from(*packet.get(11).ok_or(Error::Truncated)?);
        let end = TABLE_START + 2 * count;
        if packet.len() < end {
            return Err(Error::Truncated);
        }
        if packet.len() > end {
            return Err(Error::BadLength);
        }
        Ok(PropertyRequest {
            header,
            ids: &packet[TABLE_START..end],
        })
    }

    /// The ids asked for.
    pub fn ids(&self) -> impl Iterator<Item = u16> + 'a {
        self.ids
            .chunks_exact(2)
            .map(|id| u16::from_be_bytes([id[0], id[1]]))
    }
}

/// Builds a 0x1100 request.
pub fn encode_property_request(
    buf: &mut [u8],
    protocol: u16,
    sequence: u16,
    ids: &[u16],
) -> Result<usize, Error> {
    let count = u8::try_from(ids.len()).map_err(|_| Error::BadCount)?;
    let header = Header {
        protocol,
        sequence,
        opcode: opcode::PROPERTIES,
        status: status::REQUEST,
    };
    let mut w = header.start(buf, TABLE_START + 2 * ids.len())?;
    w.put_u8(11, count)?;
    for (i, &id) in ids.iter().enumerate() {
        w.put_u16(TABLE_START + 2 * i, id)?;
    }
    w.finish()
}

/// Length of released Virgil's answer to any 0x1100 request: the header and
/// 110 zero bytes (`docs/protocol-facts.md`, 0x1100).
pub const BARE_PROPERTIES_REPLY_LEN: usize = 120;

/// Answers a 0x1100 request that is the bare header, listing no ids, as
/// released Virgil answers: success and 110 zero bytes. Dante Controller
/// sends that request (`docs/protocol-facts.md`, 0x1100).
pub fn encode_bare_properties(buf: &mut [u8], request: &Header) -> Result<usize, Error> {
    request
        .reply(status::SUCCESS)
        .start(buf, BARE_PROPERTIES_REPLY_LEN)?
        .finish()
}

/// Builds the 0x1100 response: one row per id asked for, in order. An id
/// without a value gets netaudio's row for an unknown id: 0, then the id.
pub fn encode_properties(
    buf: &mut [u8],
    request: &Header,
    rows: &[(u16, Option<PropertyValue>)],
) -> Result<usize, Error> {
    let count = u8::try_from(rows.len()).map_err(|_| Error::BadCount)?;
    let header = Header {
        opcode: opcode::PROPERTIES,
        ..request.reply(status::SUCCESS)
    };
    let mut w = header.start(buf, TABLE_START + 4 * rows.len())?;
    w.put_u8(10, count)?;
    w.put_u8(11, count)?;
    for (i, &(id, value)) in rows.iter().enumerate() {
        let row = TABLE_START + 4 * i;
        match value {
            Some(PropertyValue::Word(value)) => {
                w.put_u16(row, id)?;
                w.put_u16(row + 2, value)?;
            }
            Some(PropertyValue::Long(value)) => {
                let at = w.reserve(4, 4)?;
                w.put_u32(usize::from(at), value)?;
                w.put_u16(row, id)?;
                w.put_u16(row + 2, at)?;
            }
            None => w.put_u16(row + 2, id)?,
        }
    }
    w.finish()
}

/// A 0x1100 response.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Properties<'a> {
    /// The header.
    pub header: Header,
    packet: &'a [u8],
    count: usize,
}

impl<'a> Properties<'a> {
    /// Parses a 0x1100 response.
    pub fn parse(datagram: &'a [u8]) -> Result<Self, Error> {
        let (header, packet) = response_of(datagram, opcode::PROPERTIES)?;
        let count = usize::from(*packet.get(11).ok_or(Error::Truncated)?);
        if packet.len() < TABLE_START + 4 * count {
            return Err(Error::Truncated);
        }
        Ok(Properties {
            header,
            packet,
            count,
        })
    }

    /// The rows: (id, word). For a 32-bit property the word is a pointer;
    /// read it with [`Properties::long`].
    pub fn rows(&self) -> impl Iterator<Item = (u16, u16)> + 'a {
        let packet = self.packet;
        (0..self.count).filter_map(move |i| {
            let row = TABLE_START + 4 * i;
            Some((u16_at(packet, row)?, u16_at(packet, row + 2)?))
        })
    }

    /// The 16-bit value of `id`.
    pub fn word(&self, id: u16) -> Option<u16> {
        self.rows().find(|&(i, _)| i == id).map(|(_, v)| v)
    }

    /// The 32-bit value of `id`, through its pointer.
    pub fn long(&self, id: u16) -> Option<u32> {
        let at = self.word(id)?;
        if usize::from(at) < TABLE_START + 4 * self.count {
            return None;
        }
        u32_at(self.packet, usize::from(at))
    }
}

/// The word after each id in a 0x1102 directory (`docs/protocol-facts.md`,
/// 0x1102). An AVIO gives [`access::SET`] to the properties Dante Controller
/// writes with 0x1101 and [`access::READ`] to its smallest and largest
/// latency; Dante Controller sends 0x1101 only to a device whose directory
/// marks the latencies with [`access::SET`].
pub mod access {
    /// Read only.
    pub const READ: u16 = 0x0001;
    /// A controller may set it.
    pub const SET: u16 = 0x0003;
}

/// Builds the 0x1102 response: byte 11 counts the entries from byte 12, each
/// a property id and its [`access`] word. With no entries it is the header
/// and two zero bytes, as netaudio's responder sends.
pub fn encode_property_directory(
    buf: &mut [u8],
    request: &Header,
    entries: &[(u16, u16)],
) -> Result<usize, Error> {
    let count = u8::try_from(entries.len()).map_err(|_| Error::BadCount)?;
    let header = Header {
        opcode: opcode::PROPERTY_DIRECTORY,
        ..request.reply(status::SUCCESS)
    };
    let mut w = header.start(buf, TABLE_START + 4 * entries.len())?;
    w.put_u8(11, count)?;
    for (i, &(id, word)) in entries.iter().enumerate() {
        w.put_u16(TABLE_START + 4 * i, id)?;
        w.put_u16(TABLE_START + 4 * i + 2, word)?;
    }
    w.finish()
}

/// A 0x1102 response.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PropertyDirectory<'a> {
    /// The header.
    pub header: Header,
    packet: &'a [u8],
    count: usize,
}

impl<'a> PropertyDirectory<'a> {
    /// Parses a 0x1102 response.
    pub fn parse(datagram: &'a [u8]) -> Result<Self, Error> {
        let (header, packet) = response_of(datagram, opcode::PROPERTY_DIRECTORY)?;
        let count = usize::from(*packet.get(11).ok_or(Error::Truncated)?);
        if packet.len() < TABLE_START + 4 * count {
            return Err(Error::Truncated);
        }
        Ok(PropertyDirectory {
            header,
            packet,
            count,
        })
    }

    /// The entries: (id, [`access`] word).
    pub fn entries(&self) -> impl Iterator<Item = (u16, u16)> + 'a {
        let packet = self.packet;
        (0..self.count).filter_map(move |i| {
            let at = TABLE_START + 4 * i;
            Some((u16_at(packet, at)?, u16_at(packet, at + 2)?))
        })
    }

    /// The [`access`] word of `id`, when listed.
    pub fn access(&self, id: u16) -> Option<u16> {
        self.entries().find(|&(i, _)| i == id).map(|(_, a)| a)
    }
}

/// The 22 bytes between the result word and the two latencies of netaudio's
/// 0x1101 latency request, which [`encode_set_latency`] sends.
pub const LATENCY_PREAMBLE: [u8; 22] = [
    0x05, 0x04, 0x82, 0x05, 0x00, 0x20, 0x02, 0x11, 0x00, 0x04, 0x83, 0x01, 0x00, 0x24, 0x03, 0x10,
    0x00, 0x04, 0x83, 0x02, 0x83, 0x06,
];
const LATENCY_REQUEST_LEN: usize = HEADER_LEN + 22 + 8;

/// Parses a 0x1101 latency request (`docs/protocol-facts.md`, 0x1101): its
/// unicast latency (0x8205) and receive latency (0x8301), in ns; a request
/// with only one of them gives it for both. Byte 11 counts 4-byte entries
/// from byte 12: an id, then a 16-bit value or, for an id with bit 0x8000,
/// the offset of a 32-bit one. Dante Controller's form and netaudio's both
/// parse. A 0x1101 request without either latency is [`Error::WrongKind`].
pub fn parse_set_latency(datagram: &[u8]) -> Result<(Header, u32, u32), Error> {
    let (header, packet) = request_of(datagram, opcode::SET_PROPERTIES)?;
    let count = usize::from(*packet.get(11).ok_or(Error::Truncated)?);
    let table_end = TABLE_START + 4 * count;
    if packet.len() < table_end {
        return Err(Error::Truncated);
    }
    let mut unicast = None;
    let mut rx = None;
    for i in 0..count {
        let row = TABLE_START + 4 * i;
        let id = u16_at(packet, row).ok_or(Error::Truncated)?;
        let slot = match id {
            property::UNICAST_LATENCY => &mut unicast,
            property::RX_LATENCY => &mut rx,
            _ => continue,
        };
        let at = usize::from(u16_at(packet, row + 2).ok_or(Error::Truncated)?);
        if at < table_end {
            return Err(Error::BadPointer);
        }
        *slot = Some(u32_at(packet, at).ok_or(Error::Truncated)?);
    }
    match (unicast, rx) {
        (Some(unicast), Some(rx)) => Ok((header, unicast, rx)),
        (Some(ns), None) | (None, Some(ns)) => Ok((header, ns, ns)),
        (None, None) => Err(Error::WrongKind),
    }
}

/// Builds the answer to a 0x1101 latency request as an AVIO gives it
/// (`docs/protocol-facts.md`, 0x1101): success, then the unicast and receive
/// latencies in force as two entries with 32-bit values.
pub fn encode_set_latency_reply(
    buf: &mut [u8],
    request: &Header,
    unicast_ns: u32,
    rx_ns: u32,
) -> Result<usize, Error> {
    let header = Header {
        opcode: opcode::SET_PROPERTIES,
        ..request.reply(status::SUCCESS)
    };
    let mut w = header.start(buf, TABLE_START + 8)?;
    w.put_u8(10, 2)?;
    w.put_u8(11, 2)?;
    for (i, (id, ns)) in [
        (property::UNICAST_LATENCY, unicast_ns),
        (property::RX_LATENCY, rx_ns),
    ]
    .into_iter()
    .enumerate()
    {
        let row = TABLE_START + 4 * i;
        let at = w.reserve(4, 4)?;
        w.put_u32(usize::from(at), ns)?;
        w.put_u16(row, id)?;
        w.put_u16(row + 2, at)?;
    }
    w.finish()
}

/// Builds a 0x1101 latency request.
pub fn encode_set_latency(
    buf: &mut [u8],
    protocol: u16,
    sequence: u16,
    latency_ns: u32,
) -> Result<usize, Error> {
    let header = Header {
        protocol,
        sequence,
        opcode: opcode::SET_PROPERTIES,
        status: status::REQUEST,
    };
    let mut w = header.start(buf, LATENCY_REQUEST_LEN)?;
    w.put_bytes(HEADER_LEN, &LATENCY_PREAMBLE)?;
    w.put_u32(HEADER_LEN + 22, latency_ns)?;
    w.put_u32(HEADER_LEN + 26, latency_ns)?;
    w.finish()
}

/// A 0x2013 or 0x3001 request: rename one channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RenameRequest<'a> {
    /// The header.
    pub header: Header,
    /// Whether the channel is a transmit channel (0x2013).
    pub transmit: bool,
    /// The channel, 1-based.
    pub channel: u16,
    /// The new name, or `None` to reset it to the default.
    pub name: Option<&'a str>,
}

/// (channel offset, pointer offset, fixed length) of a rename request.
fn rename_layout(transmit: bool) -> (usize, usize, usize) {
    if transmit {
        (14, 16, 24)
    } else {
        (12, 14, 20)
    }
}

impl<'a> RenameRequest<'a> {
    /// Parses a rename request. A name pointer of 0 or to the end of the
    /// packet means "reset".
    pub fn parse(datagram: &'a [u8]) -> Result<Self, Error> {
        let (header, packet) = Header::parse(datagram)?;
        let transmit = match header.opcode {
            opcode::SET_TX_NAME => true,
            opcode::SET_RX_NAME => false,
            _ => return Err(Error::WrongKind),
        };
        if !header.is_request() {
            return Err(Error::WrongDirection);
        }
        let (channel_at, pointer_at, fixed) = rename_layout(transmit);
        if packet.len() < fixed {
            return Err(Error::Truncated);
        }
        if packet[11] == 0 {
            return Err(Error::BadCount);
        }
        let channel = u16_at(packet, channel_at).ok_or(Error::Truncated)?;
        if channel == 0 {
            return Err(Error::BadValue);
        }
        let pointer = u16_at(packet, pointer_at).ok_or(Error::Truncated)?;
        let name = if pointer == 0 || usize::from(pointer) >= packet.len() {
            None
        } else {
            Some(required_text(packet, pointer, fixed)?)
        };
        Ok(RenameRequest {
            header,
            transmit,
            channel,
            name,
        })
    }
}

/// Builds a rename request in netaudio's layout; `None` resets the name.
pub fn encode_rename(
    buf: &mut [u8],
    protocol: u16,
    sequence: u16,
    transmit: bool,
    channel: u16,
    name: Option<&str>,
) -> Result<usize, Error> {
    let header = Header {
        protocol,
        sequence,
        opcode: if transmit {
            opcode::SET_TX_NAME
        } else {
            opcode::SET_RX_NAME
        },
        status: status::REQUEST,
    };
    let (channel_at, pointer_at, fixed) = rename_layout(transmit);
    let mut w = header.start(buf, fixed)?;
    w.put_u8(10, 2)?;
    w.put_u8(11, 1)?;
    w.put_u16(channel_at, channel)?;
    w.put_u16(pointer_at, fixed as u16)?;
    if let Some(name) = name {
        w.string(name.as_bytes(), 1)?;
    }
    w.finish()
}

/// Builds the reply to a rename, as Virgil sends it: the header, plus two
/// zero bytes for a transmit channel.
pub fn encode_rename_reply(
    buf: &mut [u8],
    request: &RenameRequest<'_>,
    status: u16,
) -> Result<usize, Error> {
    let len = if request.transmit {
        HEADER_LEN + 2
    } else {
        HEADER_LEN
    };
    request.header.reply(status).start(buf, len)?.finish()
}

const CLEAR_LEN: usize = 16;

/// Parses a 0x3014 request: the receive channel to clear. Its length must be
/// exactly 16: [`Error::Truncated`] when shorter, [`Error::BadLength`] when
/// longer.
pub fn parse_clear(datagram: &[u8]) -> Result<(Header, u16), Error> {
    let (header, packet) = request_of(datagram, opcode::CLEAR_RECEIVER)?;
    if packet.len() < CLEAR_LEN {
        return Err(Error::Truncated);
    }
    if packet.len() > CLEAR_LEN {
        return Err(Error::BadLength);
    }
    let channel = u16_at(packet, 14).ok_or(Error::Truncated)?;
    if packet[10] != 0 || packet[11] != 1 || u16_at(packet, 12) != Some(0) || channel == 0 {
        return Err(Error::BadValue);
    }
    Ok((header, channel))
}

/// Builds a 0x3014 request.
pub fn encode_clear(
    buf: &mut [u8],
    protocol: u16,
    sequence: u16,
    rx_channel: u16,
) -> Result<usize, Error> {
    let header = Header {
        protocol,
        sequence,
        opcode: opcode::CLEAR_RECEIVER,
        status: status::REQUEST,
    };
    let mut w = header.start(buf, CLEAR_LEN)?;
    w.put_u8(11, 1)?;
    w.put_u16(14, rx_channel)?;
    w.finish()
}

/// Builds the answer to a 0x2200 or 0x3200 request from a device with no
/// flows: `capacity` empty pointer slots.
pub fn encode_empty_flows(buf: &mut [u8], request: &Header, capacity: u8) -> Result<usize, Error> {
    let mut w = request
        .reply(status::SUCCESS)
        .start(buf, TABLE_START + 2 * usize::from(capacity))?;
    w.put_u8(10, capacity)?;
    w.finish()
}
