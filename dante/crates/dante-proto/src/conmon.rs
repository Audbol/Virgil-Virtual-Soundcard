//! Monitoring: the control-address answer on the cmc port, the heartbeat
//! and the change notices.
//!
//! Layouts are in `docs/protocol-facts.md` section 7. They follow what
//! released Virgil 0.8.7 sends [vcap], with field meanings from netaudio
//! where it has them [na]. Sans-IO: [`Monitor`] says what to send and when.

use alloc::collections::VecDeque;
use alloc::vec::Vec;

use crate::control::{Control, Event};
use crate::wire::{u16_at, Writer};
use crate::Error;

/// The cmc SRV port Virgil publishes (monitoring requests).
pub const CMC_PORT: u16 = 8800;
/// The port heartbeats and notices come from; the control address Virgil
/// gives in its 0x1001 answer.
pub const CONTROL_PORT: u16 = 8700;
/// Heartbeat group.
pub const HEARTBEAT_GROUP: [u8; 4] = [224, 0, 0, 233];
/// Heartbeat port.
pub const HEARTBEAT_PORT: u16 = 8708;
/// Notice (control-monitoring) group.
pub const NOTICE_GROUP: [u8; 4] = [224, 0, 0, 231];
/// Notice port.
pub const NOTICE_PORT: u16 = 8702;
/// How often a heartbeat goes out, ms.
pub const HEARTBEAT_INTERVAL: u64 = 1000;

/// Protocol id of monitoring requests.
pub const MONITORING: u16 = 0x1200;
/// Protocol id of a heartbeat.
pub const HEARTBEAT: u16 = 0xFFFE;
/// Protocol id of manufacturer messages (notices, status queries).
pub const MANUFACTURER: u16 = 0xFFFF;
/// The tag at offset 16 of heartbeats and manufacturer messages.
pub const TAG: &[u8; 8] = b"Audinate";
/// Monitoring opcode: control address.
pub const CONTROL_ADDRESS: u16 = 0x1001;

const MONITORING_HEADER: usize = 20;
const CONTROL_ADDRESS_LEN: usize = 32;
const HEARTBEAT_HEADER: usize = 32;
const NOTICE_LEN: usize = 35;
/// Receive flows Virgil reports latency for in each heartbeat [vcap].
const LATENCY_ENTRIES: u16 = 64;
/// "No signal" in a signal-presence record, as Virgil sends it [vcap].
const NO_SIGNAL: u8 = 0xFF;

/// Notice kinds: the last byte of a notice [vcap].
pub mod notice {
    /// After a receive channel was renamed.
    pub const RX_NAME: u8 = 0x02;
    /// After a route was set, or a receive channel's name reset.
    pub const ROUTE: u8 = 0x00;
    /// After a subscription's state changed, or a route was cleared.
    pub const STATUS: u8 = 0x08;
}

/// Answers a monitoring request on the cmc port. Only the control address
/// (0x1001) is answered, as Virgil does; everything else gets `None`.
///
/// `id` and `process` identify this device; `address` and `port` are the
/// control address to give out.
pub fn answer_monitoring(
    datagram: &[u8],
    id: [u8; 8],
    process: u16,
    address: [u8; 4],
    port: u16,
    out: &mut [u8],
) -> Option<usize> {
    let protocol = u16_at(datagram, 0)?;
    let declared = usize::from(u16_at(datagram, 2)?);
    let sequence = u16_at(datagram, 4)?;
    let opcode = u16_at(datagram, 6)?;
    let result = u16_at(datagram, 8)?;
    if protocol != MONITORING
        || declared != datagram.len()
        || declared != MONITORING_HEADER
        || result != 0
        || opcode != CONTROL_ADDRESS
    {
        return None;
    }
    let mut w = Writer::new(out, CONTROL_ADDRESS_LEN).ok()?;
    w.put_u16(0, MONITORING).ok()?;
    w.put_u16(4, sequence).ok()?;
    w.put_u16(6, opcode).ok()?;
    w.put_u16(8, 1).ok()?;
    w.put_u16(10, process).ok()?;
    w.put_bytes(12, &id).ok()?;
    w.put_u16(20, 1).ok()?;
    w.put_bytes(24, &address).ok()?;
    w.put_u16(28, port).ok()?;
    w.finish().ok()
}

/// Where a [`Monitor`] packet goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    /// 224.0.0.233:8708.
    Heartbeat,
    /// 224.0.0.231:8702.
    Notice,
}

/// Heartbeats and notices of one device.
#[derive(Clone, Debug)]
pub struct Monitor {
    id: [u8; 8],
    process: u16,
    sequence: u16,
    next_heartbeat: Option<u64>,
    out: VecDeque<(Group, Vec<u8>)>,
}

impl Monitor {
    /// A monitor for device `id`; the first heartbeat goes out at the first
    /// [`Monitor::poll`].
    pub fn new(id: [u8; 8], process: u16) -> Self {
        Monitor {
            id,
            process,
            sequence: 0,
            next_heartbeat: Some(0),
            out: VecDeque::new(),
        }
    }

    /// The sequence number of the last message.
    pub fn sequence(&self) -> u16 {
        self.sequence
    }

    /// Sets the sequence number the next message follows.
    pub fn set_sequence(&mut self, sequence: u16) {
        self.sequence = sequence;
    }

    fn next_sequence(&mut self) -> u16 {
        self.sequence = self.sequence.wrapping_add(1);
        self.sequence
    }

    /// When [`Monitor::poll`] next has something to do.
    pub fn next_timeout(&self) -> Option<u64> {
        self.next_heartbeat
    }

    /// Queues a heartbeat when one is due.
    pub fn poll(&mut self, now: u64, control: &Control) {
        if let Some(at) = self.next_heartbeat {
            if now >= at {
                if let Ok(packet) = self.heartbeat(control) {
                    self.out.push_back((Group::Heartbeat, packet));
                }
                // Keep the cadence; after a long pause, start again from now.
                let next = at + HEARTBEAT_INTERVAL;
                self.next_heartbeat = Some(if next <= now {
                    now + HEARTBEAT_INTERVAL
                } else {
                    next
                });
            }
        }
    }

    /// Queues the notice for a change a [`Control`] reported, if it has one
    /// (Virgil sends none for transmit renames, device renames or latency).
    pub fn on_event(&mut self, event: Event) {
        let kind = match event {
            Event::RxName(_) => notice::RX_NAME,
            Event::RxNameReset(_) | Event::Routed(_) => notice::ROUTE,
            Event::Unrouted(_) | Event::RxStatus(_) => notice::STATUS,
            Event::DeviceName | Event::TxName(_) | Event::Latency => return,
        };
        let packet = self.notice(kind);
        self.out.push_back((Group::Notice, packet));
    }

    /// The next packet to send.
    pub fn pop_transmit(&mut self) -> Option<(Group, Vec<u8>)> {
        self.out.pop_front()
    }

    /// Stops heartbeats (on shutdown).
    pub fn stop(&mut self) {
        self.next_heartbeat = None;
    }

    /// Builds the next heartbeat for `control`'s channels.
    pub fn heartbeat(&mut self, control: &Control) -> Result<Vec<u8>, Error> {
        let tx = u16::try_from(control.tx().len()).map_err(|_| Error::BadCount)?;
        let rx = u16::try_from(control.rx().len()).map_err(|_| Error::BadCount)?;
        let rate = control.format.sample_rate;
        let sequence = self.next_sequence();
        let levels = usize::from(tx) + usize::from(rx);
        let presence = 24 + levels.div_ceil(4) * 4;
        let latency = 24 + 4 * usize::from(LATENCY_ENTRIES);
        let len = HEARTBEAT_HEADER + 16 + presence + latency;
        let mut buf = alloc::vec![0u8; len];
        let mut w = Writer::new(&mut buf, len)?;
        w.put_u16(0, HEARTBEAT)?;
        w.put_u16(4, sequence)?;
        w.put_u16(6, self.process)?;
        w.put_bytes(8, &self.id)?;
        w.put_bytes(16, TAG)?;
        w.put_u16(24, 0x0008)?;
        w.put_u16(26, 0x0001)?;
        w.put_u16(28, 0x1000)?;

        // Records: length, type, extension 4, payload length, then the
        // sequence and a zero word as the extension.
        let mut at = HEARTBEAT_HEADER;
        let mut record = |w: &mut Writer<'_>, kind: u16, size: usize| -> Result<usize, Error> {
            let start = at;
            w.put_u16(start, size as u16)?;
            w.put_u16(start + 2, kind)?;
            w.put_u16(start + 4, 4)?;
            w.put_u16(start + 6, (size - 12) as u16)?;
            w.put_u16(start + 8, sequence)?;
            at += size;
            Ok(start)
        };
        // 0x8001: clock frequency offset, 0 ppb.
        record(&mut w, 0x8001, 16)?;
        // 0x8002: signal presence, no signal on any channel.
        let start = record(&mut w, 0x8002, presence)?;
        w.put_u16(start + 12, tx)?;
        w.put_u16(start + 16, rx)?;
        w.put_u16(start + 20, 0x0018)?;
        for i in 0..levels {
            w.put_u8(start + 24 + i, NO_SIGNAL)?;
        }
        // 0x8003: flow latency, 0 samples on every receive flow.
        let start = record(&mut w, 0x8003, latency)?;
        w.put_u16(start + 12, LATENCY_ENTRIES)?;
        w.put_u16(start + 16, 0x0018)?;
        w.put_u32(start + 20, rate)?;
        let n = w.finish()?;
        buf.truncate(n);
        Ok(buf)
    }

    /// Builds the next change notice of `kind` ([`notice`]).
    pub fn notice(&mut self, kind: u8) -> Vec<u8> {
        let sequence = self.next_sequence();
        let mut buf = alloc::vec![0u8; NOTICE_LEN];
        buf[0..2].copy_from_slice(&MANUFACTURER.to_be_bytes());
        buf[2..4].copy_from_slice(&(NOTICE_LEN as u16).to_be_bytes());
        buf[4..6].copy_from_slice(&sequence.to_be_bytes());
        buf[6..8].copy_from_slice(&self.process.to_be_bytes());
        buf[8..16].copy_from_slice(&self.id);
        buf[16..24].copy_from_slice(TAG);
        buf[24..26].copy_from_slice(&0x072Au16.to_be_bytes());
        buf[26..28].copy_from_slice(&0x0102u16.to_be_bytes());
        buf[32..34].copy_from_slice(&0x0001u16.to_be_bytes());
        buf[34] = kind;
        buf
    }
}

/// A heartbeat's device id and sequence, if `packet` is a heartbeat.
pub fn parse_heartbeat(packet: &[u8]) -> Option<([u8; 8], u16)> {
    if packet.len() < HEARTBEAT_HEADER
        || u16_at(packet, 0)? != HEARTBEAT
        || usize::from(u16_at(packet, 2)?) != packet.len()
        || &packet[16..24] != TAG
    {
        return None;
    }
    Some((packet[8..16].try_into().ok()?, u16_at(packet, 4)?))
}

#[cfg(test)]
mod tests;
