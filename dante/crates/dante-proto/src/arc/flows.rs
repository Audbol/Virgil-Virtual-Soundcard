//! Multicast transmit flows as Dante Controller makes them on a device whose
//! 0x1000 capability word lacks bit 0x1000 (ours, and released Virgil's):
//! 0x2201 makes one, 0x2202 deletes one, 0x2200 lists them; and 0x3200,
//! the flows a device receives. Layouts: `docs/protocol-facts.md`,
//! "0x3200 with a receive flow" and "0x2201, 0x2202 and 0x2200 with a multicast
//! flow". Offsets are from the start of the packet.

use super::{opcode, request_of, status, Header, TABLE_START};
use crate::wire::{self, u16_at, u32_at, Writer};
use crate::Error;

/// Most addresses a 0x2201 request can give (netaudio builds at most two).
pub const MAX_ADDRESSES: usize = 2;

/// Where the pointer table starts in a 0x2201 request.
const CREATE_TABLE: usize = 32;
/// The block a 0x2201 request and a 0x2200 flow point to.
const BLOCK_LEN: usize = 20;
/// The first byte of that block.
const BLOCK_TAG: u8 = 0x0A;
/// An address: tag, family, port, IPv4 address.
const ADDRESS_LEN: usize = 8;
/// The address tag we write: 8 (the length) and 2 (IPv4), as the AVIO and
/// netaudio write it. Released Virgil writes 0x80 there; both are read.
const ADDRESS_TAG: [u8; 2] = [0x08, 0x02];
/// 0x2201 answers and 0x2202 requests: count 1 at 11, zero at 12, the flow
/// at 14.
const SINGLE_LEN: usize = 16;
/// The word at 10 of a 0x2201 request.
const CREATE_MARK: u16 = 0x0101;

/// A 0x2201 request: make a multicast transmit flow.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CreateFlow<'a> {
    /// The flow number the controller chose (Dante Controller: the last of
    /// the transmit flows the device reports).
    pub flow: u16,
    /// Flags (netaudio: 0x0002 persistent, 0x0004 with addresses, 0x0010
    /// not advertised). Dante Controller sends 0x0002.
    pub flags: u16,
    /// Sample rate; 0 for the device's own.
    pub sample_rate: u32,
    /// Encoding; 0 for the device's own.
    pub encoding: u16,
    /// Frames per packet; 0 for the device's own.
    pub frames_per_packet: u16,
    /// Media class (1 in Dante Controller's requests).
    pub media_class: u16,
    /// The flow's label, if the request names it.
    pub label: Option<&'a str>,
    table: &'a [u8],
    packet: &'a [u8],
    addresses: usize,
}

impl<'a> CreateFlow<'a> {
    /// Parses a 0x2201 request. Every pointer, the block and the label are
    /// checked; channel 0 is refused ([`Error::BadValue`]).
    pub fn parse(datagram: &'a [u8]) -> Result<(Header, Self), Error> {
        let (header, packet) = request_of(datagram, opcode::CREATE_TX_FLOW)?;
        let word = |at| u16_at(packet, at).ok_or(Error::Truncated);
        if word(10)? != CREATE_MARK {
            return Err(Error::BadValue);
        }
        let flow = word(16)?;
        let flags = word(18)?;
        let sample_rate = u32_at(packet, 20).ok_or(Error::Truncated)?;
        let encoding = word(26)?;
        let addresses = usize::from(word(28)?);
        let channels = usize::from(word(30)?);
        if flow == 0 {
            return Err(Error::BadValue);
        }
        if addresses > MAX_ADDRESSES || channels == 0 {
            return Err(Error::BadCount);
        }
        let entries = addresses + channels;
        let block_at = CREATE_TABLE + 2 * entries;
        let fixed = block_at + 2;
        let block = usize::from(word(block_at)?);
        if block < fixed {
            return Err(Error::BadPointer);
        }
        if packet.len() < block + BLOCK_LEN {
            return Err(Error::Truncated);
        }
        if packet[block] != BLOCK_TAG {
            return Err(Error::BadValue);
        }
        let label_pointer = word(block + 10)?;
        let label = wire::optional_c_string(packet, label_pointer, fixed)?
            .map(wire::text)
            .transpose()?;
        let table = &packet[CREATE_TABLE..block_at];
        let request = CreateFlow {
            flow,
            flags,
            sample_rate,
            encoding,
            frames_per_packet: word(block + 8)?,
            media_class: word(block + 16)?,
            label,
            table,
            packet,
            addresses,
        };
        for i in 0..addresses {
            let at = usize::from(word(CREATE_TABLE + 2 * i)?);
            if at < fixed {
                return Err(Error::BadPointer);
            }
            if packet.len() < at + ADDRESS_LEN {
                return Err(Error::Truncated);
            }
        }
        if request.channels().any(|c| c == 0) {
            return Err(Error::BadValue);
        }
        Ok((header, request))
    }

    /// The channels, in slot order.
    pub fn channels(&self) -> impl Iterator<Item = u16> + 'a {
        self.table[2 * self.addresses..]
            .chunks_exact(2)
            .map(|w| u16::from_be_bytes([w[0], w[1]]))
    }

    /// How many channels.
    pub fn channel_count(&self) -> usize {
        self.table.len() / 2 - self.addresses
    }

    /// The addresses the request gives: (IPv4 address, port). Dante
    /// Controller gives none (the device chooses).
    pub fn addresses(&self) -> impl Iterator<Item = ([u8; 4], u16)> + 'a {
        let packet = self.packet;
        self.table[..2 * self.addresses]
            .chunks_exact(2)
            .map(move |w| {
                let at = usize::from(u16::from_be_bytes([w[0], w[1]]));
                // `parse` checked that 8 bytes follow `at`.
                let port = u16::from_be_bytes([packet[at + 2], packet[at + 3]]);
                let address = [
                    packet[at + 4],
                    packet[at + 5],
                    packet[at + 6],
                    packet[at + 7],
                ];
                (address, port)
            })
    }
}

/// Builds a 0x2201 request as Dante Controller sends it: no addresses,
/// sample rate, encoding and frames per packet the device's, media class 1.
pub fn encode_create(
    buf: &mut [u8],
    protocol: u16,
    sequence: u16,
    flow: u16,
    flags: u16,
    channels: &[u16],
) -> Result<usize, Error> {
    let count = u16::try_from(channels.len()).map_err(|_| Error::BadCount)?;
    let block_at = CREATE_TABLE + 2 * channels.len();
    let block = (block_at + 2 + 3) & !3;
    let header = Header {
        protocol,
        sequence,
        opcode: opcode::CREATE_TX_FLOW,
        status: status::REQUEST,
    };
    let mut w = header.start(buf, block + BLOCK_LEN)?;
    w.put_u16(10, CREATE_MARK)?;
    w.put_u16(12, 0x0010)?;
    w.put_u16(16, flow)?;
    w.put_u16(18, flags)?;
    w.put_u16(30, count)?;
    for (i, &channel) in channels.iter().enumerate() {
        w.put_u16(CREATE_TABLE + 2 * i, channel)?;
    }
    w.put_u16(block_at, block as u16)?;
    w.put_u8(block, BLOCK_TAG)?;
    w.put_u16(block + 16, 1)?;
    w.finish()
}

fn encode_single(buf: &mut [u8], header: Header, flow: u16) -> Result<usize, Error> {
    let mut w = header.start(buf, SINGLE_LEN)?;
    w.put_u8(11, 1)?;
    w.put_u16(14, flow)?;
    w.finish()
}

/// The answer to a 0x2201 that made `flow` (16 bytes, result 0x0001).
pub fn encode_create_reply(buf: &mut [u8], request: &Header, flow: u16) -> Result<usize, Error> {
    encode_single(buf, request.reply(status::SUCCESS), flow)
}

/// Parses a 0x2202 request: the flow to delete. Its length must be exactly
/// 16: [`Error::Truncated`] when shorter, [`Error::BadLength`] when longer.
pub fn parse_delete(datagram: &[u8]) -> Result<(Header, u16), Error> {
    let (header, packet) = request_of(datagram, opcode::DELETE_TX_FLOW)?;
    if packet.len() < SINGLE_LEN {
        return Err(Error::Truncated);
    }
    if packet.len() > SINGLE_LEN {
        return Err(Error::BadLength);
    }
    let flow = u16_at(packet, 14).ok_or(Error::Truncated)?;
    if packet[10] != 0 || packet[11] != 1 || u16_at(packet, 12) != Some(0) || flow == 0 {
        return Err(Error::BadValue);
    }
    Ok((header, flow))
}

/// Builds a 0x2202 request.
pub fn encode_delete(
    buf: &mut [u8],
    protocol: u16,
    sequence: u16,
    flow: u16,
) -> Result<usize, Error> {
    let header = Header {
        protocol,
        sequence,
        opcode: opcode::DELETE_TX_FLOW,
        status: status::REQUEST,
    };
    encode_single(buf, header, flow)
}

/// A multicast transmit flow as 0x2200 lists it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TxFlow<'a> {
    /// The flow number.
    pub flow: u16,
    /// The flags its 0x2201 request gave.
    pub flags: u16,
    /// Sample rate.
    pub sample_rate: u32,
    /// Bits per sample.
    pub bits: u16,
    /// The group it is sent to.
    pub address: [u8; 4],
    /// Its UDP port.
    pub port: u16,
    /// Frames per packet.
    pub frames_per_packet: u16,
    /// Its name (released Virgil: `<flow>_0`).
    pub name: &'a str,
    /// The transmit channel in each slot.
    pub channels: &'a [u16],
}

/// Builds the answer to a 0x2200 request: `capacity` pointer slots and the
/// records of `flows` in order (at most `capacity` of them), with result
/// [`status::MORE_PAGES`] when `more` flows follow. Each flow is written as
/// released Virgil writes it: name, address, block, record.
pub fn encode_tx_flows(
    buf: &mut [u8],
    request: &Header,
    capacity: u8,
    flows: &[TxFlow<'_>],
    more: bool,
) -> Result<usize, Error> {
    if flows.len() > usize::from(capacity) {
        return Err(Error::BadCount);
    }
    let result = if more {
        status::MORE_PAGES
    } else {
        status::SUCCESS
    };
    let mut w = request
        .reply(result)
        .start(buf, TABLE_START + 2 * usize::from(capacity))?;
    w.put_u8(10, capacity)?;
    // `flows.len() <= capacity <= u8::MAX`.
    w.put_u8(11, flows.len() as u8)?;
    for (i, flow) in flows.iter().enumerate() {
        let record = write_tx_flow(&mut w, flow)?;
        w.put_u16(TABLE_START + 2 * i, record)?;
    }
    w.finish()
}

fn write_tx_flow(w: &mut Writer<'_>, flow: &TxFlow<'_>) -> Result<u16, Error> {
    let count = u16::try_from(flow.channels.len()).map_err(|_| Error::BadCount)?;
    let name = w.string(flow.name.as_bytes(), 4)?;
    let address = usize::from(w.reserve(ADDRESS_LEN, 4)?);
    w.put_bytes(address, &ADDRESS_TAG)?;
    w.put_u16(address + 2, flow.port)?;
    w.put_bytes(address + 4, &flow.address)?;
    let block = usize::from(w.reserve(BLOCK_LEN, 4)?);
    w.put_u8(block, BLOCK_TAG)?;
    w.put_u16(block + 2, 1)?;
    w.put_u16(block + 8, flow.frames_per_packet)?;
    w.put_u16(block + 10, name)?;
    let record = w.reserve(20 + 2 * flow.channels.len(), 4)?;
    let r = usize::from(record);
    w.put_u16(r, flow.flow)?;
    w.put_u16(r + 2, flow.flags)?;
    w.put_u32(r + 4, flow.sample_rate)?;
    w.put_u16(r + 10, flow.bits)?;
    w.put_u16(r + 12, 1)?;
    w.put_u16(r + 14, count)?;
    // Offsets fit in u16: the writer stops at u16::MAX bytes.
    w.put_u16(r + 16, address as u16)?;
    for (i, &channel) in flow.channels.iter().enumerate() {
        w.put_u16(r + 18 + 2 * i, channel)?;
    }
    w.put_u16(r + 18 + 2 * flow.channels.len(), block as u16)?;
    Ok(record)
}

/// The flags word of a receive flow record (released Virgil and netaudio
/// write 1).
const RX_FLOW_FLAGS: u16 = 0x0001;
/// A receive flow record's status block: status, active, a byte 8, the
/// latency at 8.
const RX_STATUS_LEN: usize = 16;
/// The status word released Virgil 0.8.7 writes in the status block of a
/// running receive flow (a multicast one; `docs/protocol-facts.md`, "0x3200
/// with a receive flow").
pub const RX_FLOW_STATUS: u16 = 0x0009;

/// A receive flow as 0x3200 lists it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RxFlow<'a> {
    /// The flow number.
    pub flow: u16,
    /// Sample rate.
    pub sample_rate: u32,
    /// Bits per sample.
    pub bits: u16,
    /// Where it arrives: our own address (released Virgil writes its own
    /// address for a multicast flow, not the group).
    pub address: [u8; 4],
    /// The port it arrives on.
    pub port: u16,
    /// The receive channel (1-based) each slot feeds; 0 for none.
    pub rx: &'a [u16],
    /// The latency it is received at, ns.
    pub latency_ns: u32,
}

/// Builds the answer to a 0x3200 request: `capacity` pointer slots and the
/// records of `flows` in order, as many as fit in `buf` (at most
/// `capacity`), with result [`status::MORE_PAGES`] when some are left out.
/// Each slot's receive channels are a bitmap of `ceil(rx_channels / 16)`
/// words. Each record comes first and what it points to after it, as
/// netaudio writes and reads them. Returns the length and how many flows
/// it lists.
pub fn encode_rx_flows(
    buf: &mut [u8],
    request: &Header,
    capacity: u8,
    flows: &[RxFlow<'_>],
    rx_channels: u16,
) -> Result<(usize, usize), Error> {
    let mut w = request
        .reply(status::SUCCESS)
        .start(buf, TABLE_START + 2 * usize::from(capacity))?;
    w.put_u8(10, capacity)?;
    let words = rx_channels.div_ceil(16).max(1);
    let mut listed = 0u8;
    for flow in flows.iter().take(usize::from(capacity)) {
        let before = w.len();
        match write_rx_flow(&mut w, flow, words) {
            Ok(record) => {
                w.put_u16(TABLE_START + 2 * usize::from(listed), record)?;
                listed += 1;
            }
            Err(Error::NoSpace) if listed > 0 => {
                w.truncate(before);
                break;
            }
            Err(e) => return Err(e),
        }
    }
    w.put_u8(11, listed)?;
    if usize::from(listed) < flows.len() {
        w.put_u16(8, status::MORE_PAGES)?;
    }
    Ok((w.finish()?, usize::from(listed)))
}

fn write_rx_flow(w: &mut Writer<'_>, flow: &RxFlow<'_>, words: u16) -> Result<u16, Error> {
    let slots = flow.rx.len();
    let count = u16::try_from(slots).map_err(|_| Error::BadCount)?;
    let record = w.reserve(22 + 2 * slots, 4)?;
    let r = usize::from(record);
    w.put_u16(r, flow.flow)?;
    w.put_u16(r + 2, RX_FLOW_FLAGS)?;
    w.put_u32(r + 4, flow.sample_rate)?;
    w.put_u16(r + 10, flow.bits)?;
    // One interface.
    w.put_u16(r + 12, 1)?;
    w.put_u16(r + 14, count)?;
    w.put_u16(r + 16, words)?;
    let address = w.reserve(ADDRESS_LEN, 4)?;
    let a = usize::from(address);
    w.put_bytes(a, &ADDRESS_TAG)?;
    w.put_u16(a + 2, flow.port)?;
    w.put_bytes(a + 4, &flow.address)?;
    w.put_u16(r + 18, address)?;
    for (i, &rx) in flow.rx.iter().enumerate() {
        let bitmap = w.reserve(2 * usize::from(words), 2)?;
        // Channel n is bit (n - 1) % 16 of word (n - 1) / 16, big-endian.
        if (1..=words.saturating_mul(16)).contains(&rx) {
            let bit = rx - 1;
            let at = usize::from(bitmap) + 2 * usize::from(bit / 16);
            w.put_u16(at, 1 << (bit % 16))?;
        }
        w.put_u16(r + 20 + 2 * i, bitmap)?;
    }
    let status = w.reserve(RX_STATUS_LEN, 4)?;
    let s = usize::from(status);
    w.put_u16(s, RX_FLOW_STATUS)?;
    // Active.
    w.put_u16(s + 2, 1)?;
    w.put_u8(s + 4, 8)?;
    w.put_u32(s + 8, flow.latency_ns)?;
    w.put_u16(r + 20 + 2 * slots, status)?;
    Ok(record)
}

/// A 0x2200 answer read back: the flows it lists.
#[derive(Clone, Copy, Debug)]
pub struct TxFlows<'a> {
    /// The header.
    pub header: Header,
    packet: &'a [u8],
    count: usize,
}

impl<'a> TxFlows<'a> {
    /// Parses a successful 0x2200 answer. Each record, its address and its
    /// block must lie inside the packet, past the pointer table.
    pub fn parse(datagram: &'a [u8]) -> Result<Self, Error> {
        let (header, packet) = super::response_of(datagram, opcode::TX_FLOWS)?;
        let capacity = usize::from(*packet.get(10).ok_or(Error::Truncated)?);
        let count = usize::from(*packet.get(11).ok_or(Error::Truncated)?);
        if count > capacity {
            return Err(Error::BadCount);
        }
        if packet.len() < TABLE_START + 2 * capacity {
            return Err(Error::Truncated);
        }
        let flows = TxFlows {
            header,
            packet,
            count,
        };
        for i in 0..count {
            flows.flow_at(i)?;
        }
        Ok(flows)
    }

    /// How many flows.
    pub fn len(&self) -> usize {
        self.count
    }

    /// Whether it lists none.
    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// The `i`th flow.
    pub fn get(&self, i: usize) -> Option<TxFlowView<'a>> {
        if i < self.count {
            self.flow_at(i).ok()
        } else {
            None
        }
    }

    fn flow_at(&self, i: usize) -> Result<TxFlowView<'a>, Error> {
        let p = self.packet;
        let fixed = TABLE_START + 2 * usize::from(p[10]);
        let record = usize::from(u16_at(p, TABLE_START + 2 * i).ok_or(Error::Truncated)?);
        if record < fixed {
            return Err(Error::BadPointer);
        }
        let word = |at| u16_at(p, at).ok_or(Error::Truncated);
        let count = usize::from(word(record + 14)?);
        let channels_end = record + 18 + 2 * count;
        let block = usize::from(word(channels_end)?);
        let address = usize::from(word(record + 16)?);
        for at in [block, address] {
            if at < fixed {
                return Err(Error::BadPointer);
            }
        }
        if p.len() < block + BLOCK_LEN || p.len() < address + ADDRESS_LEN {
            return Err(Error::Truncated);
        }
        let name = wire::optional_c_string(p, word(block + 10)?, fixed)?
            .map(wire::text)
            .transpose()?;
        Ok(TxFlowView {
            flow: word(record)?,
            flags: word(record + 2)?,
            sample_rate: u32_at(p, record + 4).ok_or(Error::Truncated)?,
            bits: word(record + 10)?,
            address: [
                p[address + 4],
                p[address + 5],
                p[address + 6],
                p[address + 7],
            ],
            port: word(address + 2)?,
            frames_per_packet: word(block + 8)?,
            name,
            channels: &p[record + 18..channels_end],
        })
    }
}

/// One flow of a [`TxFlows`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TxFlowView<'a> {
    /// The flow number.
    pub flow: u16,
    /// Its flags.
    pub flags: u16,
    /// Sample rate.
    pub sample_rate: u32,
    /// Bits per sample.
    pub bits: u16,
    /// Where it is sent.
    pub address: [u8; 4],
    /// Its port.
    pub port: u16,
    /// Frames per packet.
    pub frames_per_packet: u16,
    /// Its name, if it has one.
    pub name: Option<&'a str>,
    channels: &'a [u8],
}

impl<'a> TxFlowView<'a> {
    /// The channels, in slot order.
    pub fn channels(&self) -> impl Iterator<Item = u16> + 'a {
        self.channels
            .chunks_exact(2)
            .map(|w| u16::from_be_bytes([w[0], w[1]]))
    }
}

#[cfg(test)]
mod tests;
