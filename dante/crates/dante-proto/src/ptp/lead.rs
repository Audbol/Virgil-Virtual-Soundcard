//! A PTPv1 leader, as released Virgil 0.8.7 leads (`docs/protocol-facts.md`
//! section 6): a Sync four times a second with the time only in the
//! Follow_Up that comes right after it, and a Delay_Resp to every
//! Delay_Req addressed to us.
//!
//! Sans-IO: ask [`Lead::poll_sync`] (monotonic time) for the Sync to send,
//! send it, then hand the PTP time it left at to [`Lead::follow_up`]. Hand
//! every message in with the PTP time it arrived at ([`Lead::on_packet`])
//! and send what [`Lead::poll_delay_resp`] gives.

use super::{
    is_default_subdomain, parse, Body, Grandmaster, Leader, PortId, ASSIST, DELAY_RESP,
    DELAY_RESP_LEN, FOLLOW_UP, FOLLOW_UP_LEN, NS, SUBDOMAIN, SYNC, SYNC_LEN,
};
use crate::Error;

/// syncInterval, log2 seconds: a Sync every 250 ms, as the AVIOs and
/// released Virgil announce [cap] [vcap].
pub const SYNC_INTERVAL_LOG: i8 = -2;
const SYNC_INTERVAL: i64 = NS / 4;
/// Released Virgil leads with stratum 254, variance 0, not preferred: any
/// AVIO (stratum 157) is the better leader [vcap] [cap].
pub const LEADER_STRATUM: u8 = 254;
/// The only clock identifier seen [cap] [vcap].
const IDENTIFIER: [u8; 4] = *b"DFLT";
/// Delay_Req waiting for their answer; more are dropped.
const WAITING: usize = 8;

/// Counters.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LeadStats {
    /// Syncs sent.
    pub syncs: u64,
    /// Delay_Req answered.
    pub delay_resps: u64,
    /// Delay_Req dropped because too many were waiting.
    pub dropped: u64,
}

/// A PTPv1 leader.
#[derive(Clone, Debug)]
pub struct Lead {
    me: PortId,
    sequence: u16,
    next_sync: i64,
    follow_up: Option<u16>,
    waiting: [Option<(PortId, u16, i64)>; WAITING],
    stats: LeadStats,
    preferred: bool,
}

impl Lead {
    /// A leader sending as `me` (uuid = our MAC, port 1); its first Sync is
    /// due at monotonic time `now`.
    pub fn new(me: PortId, now: i64) -> Self {
        Lead {
            me,
            sequence: 0,
            next_sync: now,
            follow_up: None,
            waiting: [None; WAITING],
            stats: LeadStats::default(),
            preferred: false,
        }
    }

    /// Makes our Syncs say grandmasterPreferred (Dante Controller's
    /// Preferred Leader), which wins before stratum in the comparison
    /// ([`Leader::better_than`]), as an AVIO that was Preferred Leader led
    /// with it (`docs/protocol-facts.md` section 6).
    pub fn set_preferred(&mut self, preferred: bool) {
        self.preferred = preferred;
    }

    /// Whether our Syncs say grandmasterPreferred.
    pub fn preferred(&self) -> bool {
        self.preferred
    }

    /// What our Syncs say about us, to compare with other leaders
    /// ([`Leader::better_than`]).
    pub fn leader(&self) -> Leader {
        Leader {
            source: self.me,
            grandmaster: Grandmaster {
                technology: 1,
                uuid: self.me.uuid,
                port: self.me.port,
                sequence: self.sequence,
                stratum: LEADER_STRATUM,
                identifier: IDENTIFIER,
                variance: 0,
                preferred: self.preferred,
                boundary: false,
            },
            interval: SYNC_INTERVAL_LOG,
        }
    }

    /// Counters.
    pub fn stats(&self) -> LeadStats {
        self.stats
    }

    /// When the next Sync is due (monotonic), or now if a Delay_Resp waits.
    pub fn next_timeout(&self) -> i64 {
        if self.waiting.iter().any(Option::is_some) {
            i64::MIN
        } else {
            self.next_sync
        }
    }

    /// The Sync to send now, if one is due at monotonic time `now`: written
    /// to `out`, with its length. Then send it and call [`Lead::follow_up`].
    pub fn poll_sync(&mut self, now: i64, out: &mut [u8]) -> Option<usize> {
        if now < self.next_sync {
            return None;
        }
        self.sequence = self.sequence.wrapping_add(1);
        let n = write_sync(out, &self.leader()).ok()?;
        // Keep the cadence; after a long pause, start again from now.
        let next = self.next_sync.saturating_add(SYNC_INTERVAL);
        self.next_sync = if next <= now {
            now.saturating_add(SYNC_INTERVAL)
        } else {
            next
        };
        self.follow_up = Some(self.sequence);
        self.stats.syncs += 1;
        Some(n)
    }

    /// The Follow_Up of the Sync just sent, which left at PTP time
    /// `precise`: written to `out`, with its length.
    pub fn follow_up(&mut self, precise: i64, out: &mut [u8]) -> Option<usize> {
        let sequence = self.follow_up.take()?;
        write_follow_up(out, self.me, sequence, precise).ok()
    }

    /// Takes a message that arrived at PTP time `at`, on either port.
    /// Returns whether it was a Delay_Req to us, to be answered.
    pub fn on_packet(&mut self, at: i64, packet: &[u8]) -> bool {
        let Ok(message) = parse(packet) else {
            return false;
        };
        let h = message.header;
        let Body::DelayReq { parent, .. } = message.body else {
            return false;
        };
        if !is_default_subdomain(&h.subdomain) || h.source == self.me || parent.uuid != self.me.uuid
        {
            return false;
        }
        match self.waiting.iter_mut().find(|w| w.is_none()) {
            Some(slot) => {
                *slot = Some((h.source, h.sequence, at));
                true
            }
            None => {
                self.stats.dropped += 1;
                false
            }
        }
    }

    /// The next Delay_Resp to send, if one waits: written to `out`, with its
    /// length.
    pub fn poll_delay_resp(&mut self, out: &mut [u8]) -> Option<usize> {
        let slot = self.waiting.iter_mut().find(|w| w.is_some())?;
        let (requester, sequence, at) = slot.take()?;
        let n = write_delay_resp(out, self.me, at, requester, sequence).ok()?;
        self.stats.delay_resps += 1;
        Some(n)
    }
}

/// The header: version 1, network version 1, `_DFLT`, message type, our
/// port identity, sequence, control and flags [std].
fn header(out: &mut [u8], kind: u8, me: PortId, sequence: u16, control: u8, flags: u16) {
    out[0..2].copy_from_slice(&1u16.to_be_bytes());
    out[2..4].copy_from_slice(&1u16.to_be_bytes());
    out[4..4 + SUBDOMAIN.len()].copy_from_slice(SUBDOMAIN);
    out[20] = kind;
    out[21] = 1; // Ethernet
    out[22..28].copy_from_slice(&me.uuid);
    out[28..30].copy_from_slice(&me.port.to_be_bytes());
    out[30..32].copy_from_slice(&sequence.to_be_bytes());
    out[32] = control;
    out[34..36].copy_from_slice(&flags.to_be_bytes());
}

/// A timestamp: u32 seconds, then nanoseconds [std].
fn put_timestamp(out: &mut [u8], at: usize, ns: i64) {
    let seconds = ns.div_euclid(NS) as u32;
    let nanoseconds = ns.rem_euclid(NS) as u32;
    out[at..at + 4].copy_from_slice(&seconds.to_be_bytes());
    out[at + 4..at + 8].copy_from_slice(&nanoseconds.to_be_bytes());
}

/// Writes the Sync of `leader` (its grandmaster sequence is the Sync's) as
/// released Virgil does: flags assist, origin 0, the grandmaster fields
/// again as the local ones, parent = itself (`docs/protocol-facts.md`
/// section 6). Returns its length, 124.
pub fn write_sync(out: &mut [u8], leader: &Leader) -> Result<usize, Error> {
    let out = out.get_mut(..SYNC_LEN).ok_or(Error::NoSpace)?;
    out.fill(0);
    let g = &leader.grandmaster;
    header(out, 1, leader.source, g.sequence, SYNC, ASSIST);
    out[53] = g.technology;
    out[54..60].copy_from_slice(&g.uuid);
    out[60..62].copy_from_slice(&g.port.to_be_bytes());
    out[62..64].copy_from_slice(&g.sequence.to_be_bytes());
    out[67] = g.stratum;
    out[68..72].copy_from_slice(&g.identifier);
    out[74..76].copy_from_slice(&g.variance.to_be_bytes());
    out[77] = u8::from(g.preferred);
    out[79] = u8::from(g.boundary);
    out[83] = leader.interval as u8;
    out[86..88].copy_from_slice(&g.variance.to_be_bytes());
    out[95] = g.stratum;
    out[96..100].copy_from_slice(&g.identifier);
    out[101] = 1;
    out[102..108].copy_from_slice(&leader.source.uuid);
    out[110..112].copy_from_slice(&leader.source.port.to_be_bytes());
    Ok(SYNC_LEN)
}

/// Writes the Follow_Up of our Sync `sequence`, which left at PTP time
/// `precise` (ns). Returns its length, 52.
pub fn write_follow_up(
    out: &mut [u8],
    me: PortId,
    sequence: u16,
    precise: i64,
) -> Result<usize, Error> {
    let out = out.get_mut(..FOLLOW_UP_LEN).ok_or(Error::NoSpace)?;
    out.fill(0);
    header(out, 2, me, sequence, FOLLOW_UP, 0);
    out[42..44].copy_from_slice(&sequence.to_be_bytes());
    put_timestamp(out, 44, precise);
    Ok(FOLLOW_UP_LEN)
}

/// Writes the Delay_Resp to `requester`'s Delay_Req `sequence`, received at
/// PTP time `receipt` (ns), with its sequence in the header as released
/// Virgil does. Returns its length, 60.
pub fn write_delay_resp(
    out: &mut [u8],
    me: PortId,
    receipt: i64,
    requester: PortId,
    sequence: u16,
) -> Result<usize, Error> {
    let out = out.get_mut(..DELAY_RESP_LEN).ok_or(Error::NoSpace)?;
    out.fill(0);
    header(out, 2, me, sequence, DELAY_RESP, 0);
    put_timestamp(out, 40, receipt);
    out[49] = 1;
    out[50..56].copy_from_slice(&requester.uuid);
    out[56..58].copy_from_slice(&requester.port.to_be_bytes());
    out[58..60].copy_from_slice(&sequence.to_be_bytes());
    Ok(DELAY_RESP_LEN)
}
