//! Flows this device transmits: the answers to other devices' flow requests
//! on UDP 4455 (0x0100 allocate, 0x0101 stop, 0x0102 remap), keepalives,
//! the multicast flows a controller made (put here by the caller), and the
//! table of flows the audio thread sends.
//!
//! Limits and result codes follow netaudio's responder
//! (`docs/protocol-facts.md` section 4); a flow ends when its receiver stops
//! sending keepalives (section 5). Sans-IO: times are milliseconds from any
//! fixed point.

use alloc::string::String;
use alloc::vec::Vec;

use crate::flow::{
    self, encode_allocate_reply, encode_status, opcode, status, AllocateRequest, Endpoint,
    RemapReply, RemapRequest, StopRequest,
};
use crate::media::{self, Encoding};

/// Largest media payload a flow may need, bytes [na].
pub const MAX_PAYLOAD: usize = 1472;
/// Most frames per packet at 44.1 and 48 kHz [na]; see
/// [`max_frames_per_packet`] for the other rates.
pub const MAX_FRAMES_PER_PACKET: u16 = 48;

/// Most frames per packet at `sample_rate`: [`MAX_FRAMES_PER_PACKET`] at
/// 44.1 and 48 kHz, twice that at 88.2 and 96 kHz (1 ms at 96 kHz, ours:
/// Dante Virtual Soundcard at 96 kHz asks for 60, `docs/protocol-facts.md`
/// section 4).
pub const fn max_frames_per_packet(sample_rate: u32) -> u16 {
    if sample_rate > 48_000 {
        2 * MAX_FRAMES_PER_PACKET
    } else {
        MAX_FRAMES_PER_PACKET
    }
}
/// How long a new flow may go without a keepalive, ms [na].
pub const KEEPALIVE_GRACE: u64 = 5_000;
/// How long a flow may go between keepalives, ms [na].
pub const KEEPALIVE_DEADLINE: u64 = 2_000;

/// What this device can transmit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Config {
    /// Transmit channels.
    pub channels: u16,
    /// Sample rate, Hz.
    pub sample_rate: u32,
    /// Sample width.
    pub encoding: Encoding,
    /// Most flows at once.
    pub max_flows: u16,
    /// Most slots in one flow.
    pub max_slots: u16,
}

impl Config {
    /// The frames per packet a flow of `slots` slots may ask for:
    /// `ceil(rate × 62.5 µs)` to `min(max, (1472 − 9) / (slots × bytes))`,
    /// max from [`max_frames_per_packet`].
    pub fn frames_per_packet(&self, slots: usize) -> core::ops::RangeInclusive<u16> {
        let minimum = (u64::from(self.sample_rate) * 62_500).div_ceil(1_000_000_000);
        let frame = slots.max(1) * self.encoding.bytes();
        let maximum = ((MAX_PAYLOAD - media::HEADER_LEN) / frame)
            .min(usize::from(max_frames_per_packet(self.sample_rate)));
        (minimum.max(1) as u16)..=(maximum as u16)
    }
}

/// A flow another device asked this device for, or a multicast flow.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Flow {
    /// Flow id, 1 to [`Config::max_flows`].
    pub id: u16,
    /// Changes whenever the flow is replaced; never 0.
    pub generation: u32,
    /// Where the media goes; keepalives come from here.
    pub destination: Endpoint,
    /// The transmit channel of each slot, 1-based; 0 sends silence.
    pub slots: Vec<u16>,
    /// Frames in each packet.
    pub frames_per_packet: u16,
    /// The receiver's host name; empty for a multicast flow.
    pub receiver: String,
    /// The receiver's name for the flow.
    pub name: String,
    deadline: u64,
}

/// The deadline of a multicast flow: it has no receiver to keep it alive.
const NEVER: u64 = u64::MAX;

impl Flow {
    /// Whether it is a multicast flow ([`Transmitter::add_multicast`]).
    pub fn is_multicast(&self) -> bool {
        self.deadline == NEVER
    }
}

/// What a request changed, for whoever drives the audio thread.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    /// A new flow, by id.
    Added(u16),
    /// A flow got new slots.
    Remapped(u16),
    /// A flow was stopped, or its receiver went quiet.
    Removed(u16),
}

impl Change {
    /// The flow's id.
    pub fn id(self) -> u16 {
        match self {
            Change::Added(id) | Change::Remapped(id) | Change::Removed(id) => id,
        }
    }
}

/// The flows this device transmits.
#[derive(Clone, Debug)]
pub struct Transmitter {
    config: Config,
    flows: Vec<Flow>,
    generation: u32,
    changes: Vec<Change>,
}

impl Transmitter {
    /// No flows yet.
    pub fn new(config: Config) -> Self {
        Transmitter {
            config,
            flows: Vec::new(),
            generation: 0,
            changes: Vec::new(),
        }
    }

    /// The configuration.
    pub fn config(&self) -> &Config {
        &self.config
    }

    /// The flows, in the order they were made.
    pub fn flows(&self) -> &[Flow] {
        &self.flows
    }

    /// What changed since the last call.
    pub fn take_changes(&mut self) -> Vec<Change> {
        core::mem::take(&mut self.changes)
    }

    /// Answers a flow-control request received at `now`. Writes the reply
    /// to `out` and returns its length; `None` for anything that is not a
    /// request we can parse (replies, damaged packets).
    pub fn answer(&mut self, now: u64, request: &[u8], out: &mut [u8]) -> Option<usize> {
        let header = flow::parse_header(request).ok()?;
        if !header.is_request() {
            return None;
        }
        if header.protocol != flow::REVISION {
            return encode_status(out, &header, status::UNSUPPORTED_REVISION).ok();
        }
        match header.opcode {
            opcode::ALLOCATE => {
                let request = AllocateRequest::parse(request).ok()?;
                let status = self.allocate(now, &request);
                match status {
                    Ok((code, id)) => {
                        let generation = self.flow(id)?.generation;
                        encode_allocate_reply(out, &header, code, id, generation, &[1]).ok()
                    }
                    Err(code) => encode_status(out, &header, code).ok(),
                }
            }
            opcode::STOP => {
                let request = StopRequest::parse(request).ok()?;
                let code = match self.find(request.flow_id, request.generation) {
                    Ok(i) => {
                        let id = self.flows.remove(i).id;
                        self.changes.push(Change::Removed(id));
                        status::SUCCESS
                    }
                    Err(code) => code,
                };
                encode_status(out, &header, code).ok()
            }
            opcode::REMAP => {
                let request = RemapRequest::parse(request).ok()?;
                let i = match self.find(request.flow_id, request.generation) {
                    Ok(i) => i,
                    Err(code) => return encode_status(out, &header, code).ok(),
                };
                if request.slot_count() != self.flows[i].slots.len() {
                    return encode_status(out, &header, status::SLOT_COUNT_MISMATCH).ok();
                }
                let (slots, code) = self.channels(request.slots());
                let Some(slots) = slots else {
                    return encode_status(out, &header, code).ok();
                };
                let flow = &mut self.flows[i];
                flow.slots = slots;
                let (id, generation) = (flow.id, flow.generation);
                self.changes.push(Change::Remapped(id));
                RemapReply::encode(out, &header, code, id, generation).ok()
            }
            _ => None,
        }
    }

    /// The slots of a request, unknown channels made empty, and the result:
    /// success, success with a warning, or `None` with "no channel".
    fn channels(&self, slots: impl Iterator<Item = u16>) -> (Option<Vec<u16>>, u16) {
        let mut code = status::SUCCESS;
        let slots: Vec<u16> = slots
            .map(|channel| {
                if channel > self.config.channels {
                    code = status::UNKNOWN_CHANNEL;
                    0
                } else {
                    channel
                }
            })
            .collect();
        if slots.iter().all(|&channel| channel == 0) {
            return (None, status::NO_CHANNEL);
        }
        (Some(slots), code)
    }

    fn allocate(&mut self, now: u64, request: &AllocateRequest<'_>) -> Result<(u16, u16), u16> {
        let config = self.config;
        let count = request.slot_count();
        let unicast = self.flows.iter().filter(|f| !f.is_multicast()).count();
        // Another rate: 0x0301, as AVIO-DAI2 and released Virgil answer
        // (netaudio answers 0x03F0; `docs/protocol-facts.md` section 4).
        if request.sample_rate != config.sample_rate {
            return Err(status::NO_CHANNEL);
        }
        if unicast >= usize::from(config.max_flows)
            || request.interface_count() != 1
            || count == 0
            || count > usize::from(config.max_slots)
            || request.bits & 0xFFFF != config.encoding.bits()
        {
            return Err(status::RESOURCE_UNAVAILABLE);
        }
        let (slots, code) = self.channels(request.slots());
        let slots = slots.ok_or(code)?;
        let destination = request
            .endpoints()
            .next()
            .ok_or(status::INVALID_DESTINATION)?;
        if !destination.is_unicast_ipv4() {
            return Err(status::INVALID_DESTINATION);
        }
        if !config
            .frames_per_packet(count)
            .contains(&request.frames_per_packet)
        {
            return Err(status::RESOURCE_UNAVAILABLE);
        }
        let id = (1..=config.max_flows)
            .find(|id| self.flows.iter().all(|f| f.id != *id))
            .ok_or(status::RESOURCE_UNAVAILABLE)?;
        self.generation = self.generation.wrapping_add(1).max(1);
        self.flows.push(Flow {
            id,
            generation: self.generation,
            destination,
            slots,
            frames_per_packet: request.frames_per_packet,
            receiver: request.host_name.into(),
            name: request.flow_name.into(),
            deadline: now + KEEPALIVE_GRACE,
        });
        self.changes.push(Change::Added(id));
        Ok((code, id))
    }

    fn flow(&self, id: u16) -> Option<&Flow> {
        self.flows.iter().find(|f| f.id == id)
    }

    fn find(&self, id: u16, generation: u32) -> Result<usize, u16> {
        // A receiver cannot stop or remap a multicast flow.
        let i = self
            .flows
            .iter()
            .position(|f| f.id == id && !f.is_multicast())
            .ok_or(status::UNKNOWN_FLOW)?;
        if self.flows[i].generation != generation {
            return Err(status::STALE_GENERATION);
        }
        Ok(i)
    }

    /// Takes a datagram that came back to the media socket at `now` from
    /// `address`:`port`. A keepalive from a flow's destination keeps that
    /// flow alive. Returns whether it was one.
    pub fn heard(&mut self, now: u64, address: [u8; 4], port: u16, datagram: &[u8]) -> bool {
        if !media::is_keepalive(datagram) {
            return false;
        }
        let mut any = false;
        for flow in &mut self.flows {
            if flow.destination.address == address && flow.destination.port == port {
                flow.deadline = flow.deadline.max(now + KEEPALIVE_DEADLINE);
                any = true;
            }
        }
        any
    }

    /// When the next flow runs out of keepalives.
    pub fn next_timeout(&self) -> Option<u64> {
        self.flows
            .iter()
            .filter(|f| !f.is_multicast())
            .map(|f| f.deadline)
            .min()
    }

    /// Adds multicast flow `id` to `destination` (a multicast group), its
    /// slots `slots`, `frames_per_packet` frames a packet. Refused (`false`)
    /// when another flow has the id, the destination is not a multicast
    /// group, or the slots or frames per packet are outside what
    /// [`Config`] allows; the caller tries again later.
    pub fn add_multicast(
        &mut self,
        id: u16,
        destination: Endpoint,
        slots: &[u16],
        frames_per_packet: u16,
        name: &str,
    ) -> bool {
        let a = destination.address;
        if id == 0
            || self.flow(id).is_some()
            || destination.family != flow::FAMILY_IPV4
            || destination.port == 0
            || !(224..=239).contains(&a[0])
            || slots.is_empty()
            || slots.len() > usize::from(self.config.max_slots)
            || slots.iter().any(|&c| c > self.config.channels)
            || !(1..=max_frames_per_packet(self.config.sample_rate)).contains(&frames_per_packet)
        {
            return false;
        }
        self.generation = self.generation.wrapping_add(1).max(1);
        self.flows.push(Flow {
            id,
            generation: self.generation,
            destination,
            slots: slots.into(),
            frames_per_packet,
            receiver: String::new(),
            name: name.into(),
            deadline: NEVER,
        });
        self.changes.push(Change::Added(id));
        true
    }

    /// Removes multicast flow `id`. Returns whether there was one.
    pub fn remove_multicast(&mut self, id: u16) -> bool {
        let Some(i) = self
            .flows
            .iter()
            .position(|f| f.id == id && f.is_multicast())
        else {
            return false;
        };
        self.flows.remove(i);
        self.changes.push(Change::Removed(id));
        true
    }

    /// Ends the flows whose receivers went quiet.
    pub fn expire(&mut self, now: u64) {
        let changes = &mut self.changes;
        self.flows.retain(|flow| {
            let alive = now < flow.deadline;
            if !alive {
                changes.push(Change::Removed(flow.id));
            }
            alive
        });
    }

    /// Ends every flow (on shutdown).
    pub fn clear(&mut self) {
        for flow in self.flows.drain(..) {
            self.changes.push(Change::Removed(flow.id));
        }
    }
}

#[cfg(test)]
mod tests;
