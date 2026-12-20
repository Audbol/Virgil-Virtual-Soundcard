//! Multicast transmit flows a controller makes on this device: 0x2201,
//! 0x2202 and the 0x2200 list (`docs/protocol-facts.md`, "0x2201, 0x2202
//! and 0x2200 with a multicast flow"). The flows are kept here; the caller
//! sends their audio and publishes them when [`Event::Multicast`] says one
//! changed.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use super::{range_request, reply, Control, Event, FLOW_SLOTS};
use crate::arc::flows::{self, CreateFlow, TxFlow};
use crate::arc::{status, Header};
use crate::Error;

/// UDP port multicast flows go to: the AVIO's and released Virgil's [cap].
pub const MULTICAST_PORT: u16 = 4321;
/// Frames per packet of a multicast flow at 44.1 and 48 kHz when the
/// request leaves it to the device: the AVIO's and released Virgil's (16)
/// [cap].
pub const MULTICAST_FPP: u16 = 16;

/// Frames per packet of a multicast flow at `sample_rate` when the request
/// leaves it to the device: [`MULTICAST_FPP`] at 44.1 and 48 kHz, twice
/// that at 88.2 and 96 kHz, as AVIO-DAI2 sends its own (16 at 44.1 and
/// 48 kHz, 32 at 96 kHz, `docs/protocol-facts.md` section 4): about a
/// third of a millisecond at every rate, and half the packets at 96 kHz.
pub const fn multicast_frames_per_packet(sample_rate: u32) -> u16 {
    if sample_rate > 48_000 {
        2 * MULTICAST_FPP
    } else {
        MULTICAST_FPP
    }
}
/// Transmit flow numbers, 1 to this: what 0x1000 reports (Virgil's form).
pub const TX_FLOW_NUMBERS: u16 = 64;
/// The answer to a 0x2201 we refuse: 0x0030, the answer Dante Controller got
/// before we knew 0x2201; it made no flow and showed no error
/// (`captures/owner-pc/owner-pc-2026-12-14-dc-creates-flow-on-vd-home.pcapng`).
pub const REFUSED_FLOW: u16 = status::FRONTEND_UNAVAILABLE;
/// The flags of a flow made without a request (restored from a file):
/// Dante Controller's, persistent.
pub const PERSISTENT: u16 = 0x0002;
/// Channels per multicast flow: what 0x1000 reports, `min(tx, 8)`.
pub const MAX_SLOTS: u16 = 8;

/// A multicast transmit flow.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MulticastFlow {
    /// Its number, 1 to [`TX_FLOW_NUMBERS`].
    pub flow: u16,
    /// The flags of the request that made it.
    pub flags: u16,
    /// The transmit channel of each slot.
    pub channels: Vec<u16>,
    /// The group it is sent to.
    pub group: [u8; 4],
    /// Its port.
    pub port: u16,
    /// Frames per packet.
    pub frames_per_packet: u16,
    /// How many groups were tried before this one (see
    /// [`multicast_group`]).
    pub attempt: u8,
}

impl MulticastFlow {
    /// Its name, as released Virgil names it (`64_0`) [vcap].
    pub fn name(&self) -> String {
        format!("{}_0", self.flow)
    }
}

/// The group for flow `flow` of the device `id`, try `attempt`: an address
/// in 239.255.0.0/16, the range the AVIO's and released Virgil's flows use
/// [cap], from a hash of the three, never in 239.255.255.0/24 (SSDP and SAP
/// use addresses there) and never ending in 0 or 255.
pub fn multicast_group(id: [u8; 8], flow: u16, attempt: u8) -> [u8; 4] {
    // FNV-1a, 32 bits.
    let mut hash: u32 = 0x811C_9DC5;
    for byte in id
        .iter()
        .chain(flow.to_be_bytes().iter())
        .chain([attempt].iter())
    {
        hash ^= u32::from(*byte);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    let third = (hash >> 8) % 255;
    let fourth = 1 + (hash & 0xFF) % 254;
    // Both fit in a byte: 0..=254 and 1..=254.
    [239, 255, third as u8, fourth as u8]
}

/// Whether `address` is an IPv4 multicast address.
fn is_multicast(address: [u8; 4]) -> bool {
    (224..=239).contains(&address[0])
}

impl Control {
    /// The multicast transmit flows, in the order they were made.
    pub fn multicast(&self) -> &[MulticastFlow] {
        &self.multicast
    }

    /// Makes multicast flow `flow` of `channels` (restoring it from a
    /// file): the device's format, [`multicast_frames_per_packet`], a group from
    /// [`multicast_group`] that no other flow here uses. Refused
    /// ([`Error::BadValue`]) as a 0x2201 would be.
    pub fn add_multicast(&mut self, flow: u16, channels: &[u16]) -> Result<(), Error> {
        self.check_flow(flow, channels)?;
        let fpp = multicast_frames_per_packet(self.format.sample_rate);
        self.push_multicast(flow, PERSISTENT, channels, None, fpp);
        Ok(())
    }

    /// Deletes multicast flow `flow`. Returns whether there was one.
    pub fn remove_multicast(&mut self, flow: u16) -> bool {
        let before = self.multicast.len();
        self.multicast.retain(|f| f.flow != flow);
        let removed = self.multicast.len() != before;
        if removed {
            self.events.push_back(Event::Multicast(flow));
        }
        removed
    }

    /// Moves flow `flow` to the next group from [`multicast_group`] (when
    /// another device turned out to use its group). Returns the new group.
    pub fn regroup_multicast(&mut self, flow: u16) -> Option<[u8; 4]> {
        let i = self.multicast.iter().position(|f| f.flow == flow)?;
        let start = self.multicast[i].attempt.wrapping_add(1);
        let (group, attempt) = self.free_group(flow, start);
        let f = &mut self.multicast[i];
        f.group = group;
        f.attempt = attempt;
        f.port = MULTICAST_PORT;
        self.events.push_back(Event::Multicast(flow));
        Some(group)
    }

    /// The first group from `start` that no other flow here uses (with at
    /// most [`TX_FLOW_NUMBERS`] flows, one of 256 tries is free).
    fn free_group(&self, flow: u16, start: u8) -> ([u8; 4], u8) {
        let mut attempt = start;
        for _ in 0..=u8::MAX {
            let group = multicast_group(self.id, flow, attempt);
            if self
                .multicast
                .iter()
                .all(|f| f.flow == flow || f.group != group)
            {
                return (group, attempt);
            }
            attempt = attempt.wrapping_add(1);
        }
        (multicast_group(self.id, flow, start), start)
    }

    fn check_flow(&self, flow: u16, channels: &[u16]) -> Result<(), Error> {
        let tx = self.tx.len();
        let slots = usize::from(MAX_SLOTS).min(tx);
        if flow == 0
            || flow > TX_FLOW_NUMBERS
            || self.multicast.iter().any(|f| f.flow == flow)
            || channels.is_empty()
            || channels.len() > slots
            || channels.iter().any(|&c| c == 0 || usize::from(c) > tx)
        {
            return Err(Error::BadValue);
        }
        Ok(())
    }

    fn push_multicast(
        &mut self,
        flow: u16,
        flags: u16,
        channels: &[u16],
        address: Option<([u8; 4], u16)>,
        frames_per_packet: u16,
    ) {
        let (group, port, attempt) = match address {
            Some((group, port)) => (group, port, 0),
            None => {
                let (group, attempt) = self.free_group(flow, 0);
                (group, MULTICAST_PORT, attempt)
            }
        };
        self.multicast.push(MulticastFlow {
            flow,
            flags,
            channels: channels.into(),
            group,
            port,
            frames_per_packet,
            attempt,
        });
        self.events.push_back(Event::Multicast(flow));
    }

    /// 0x2201.
    pub(super) fn create_flow(
        &mut self,
        datagram: &[u8],
        header: &Header,
        out: &mut [u8],
    ) -> Option<usize> {
        let request = match CreateFlow::parse(datagram) {
            Ok((_, request)) => request,
            Err(Error::Truncated) => return reply(out, header, status::TOO_SHORT),
            Err(_) => return reply(out, header, REFUSED_FLOW),
        };
        let channels: Vec<u16> = request.channels().collect();
        let address = request.addresses().next();
        let format = self.format;
        let frames_per_packet = match request.frames_per_packet {
            0 => multicast_frames_per_packet(format.sample_rate),
            n if (self.fpp.min..=self.fpp.max).contains(&n) => n,
            _ => return reply(out, header, REFUSED_FLOW),
        };
        if self.check_flow(request.flow, &channels).is_err()
            || request.media_class != 1
            || (request.sample_rate != 0 && request.sample_rate != format.sample_rate)
            || (request.encoding != 0 && request.encoding != format.bits)
            || address.is_some_and(|(group, port)| !is_multicast(group) || port == 0)
        {
            return reply(out, header, REFUSED_FLOW);
        }
        self.push_multicast(
            request.flow,
            request.flags,
            &channels,
            address,
            frames_per_packet,
        );
        flows::encode_create_reply(out, header, request.flow).ok()
    }

    /// 0x2202. Deleting a flow that is not there succeeds too.
    pub(super) fn delete_flow(
        &mut self,
        datagram: &[u8],
        header: &Header,
        out: &mut [u8],
    ) -> Option<usize> {
        match flows::parse_delete(datagram) {
            Ok((_, flow)) => {
                self.remove_multicast(flow);
                reply(out, header, status::SUCCESS)
            }
            Err(Error::Truncated) => reply(out, header, status::TOO_SHORT),
            Err(Error::BadLength) => reply(out, header, status::TOO_LONG),
            Err(_) => reply(out, header, REFUSED_FLOW),
        }
    }

    /// 0x2200: the multicast flows from the first flow number asked for, a
    /// page of up to [`FLOW_SLOTS`].
    pub(super) fn tx_flows(
        &self,
        datagram: &[u8],
        header: &Header,
        out: &mut [u8],
    ) -> Option<usize> {
        let request = match range_request(datagram) {
            Ok(request) => request,
            Err(code) => return reply(out, header, code),
        };
        let from = request.first().map_or(1, |(first, _)| first.max(1));
        let mut wanted: Vec<&MulticastFlow> =
            self.multicast.iter().filter(|f| f.flow >= from).collect();
        wanted.sort_by_key(|f| f.flow);
        let page = usize::from(FLOW_SLOTS);
        let more = wanted.len() > page;
        wanted.truncate(page);
        let names: Vec<String> = wanted.iter().map(|f| f.name()).collect();
        let records: Vec<TxFlow<'_>> = wanted
            .iter()
            .zip(&names)
            .map(|(f, name)| TxFlow {
                flow: f.flow,
                flags: f.flags,
                sample_rate: self.format.sample_rate,
                bits: self.format.bits,
                address: f.group,
                port: f.port,
                frames_per_packet: f.frames_per_packet,
                name,
                channels: &f.channels,
            })
            .collect();
        flows::encode_tx_flows(out, header, FLOW_SLOTS, &records, more).ok()
    }
}
