//! Flows this device receives: from the routes a controller set (which
//! transmit channel of which device feeds each receive channel) and where
//! mDNS says those devices are, to 0x0100 requests, their replies, 0x0101
//! when a flow is no longer needed, and the subscription status of each
//! receive channel.
//!
//! Each flow carries up to [`Config::slots`] channels of one transmitting
//! device and gets its own media port from a pool the caller binds, so the
//! socket a packet arrives on says which flow it belongs to. When the
//! channels wanted from a device change, its flows are stopped and asked
//! for again. Layouts and status codes: `docs/protocol-facts.md` sections 3
//! and 4. Sans-IO: times are milliseconds from any fixed point.
//!
//! A running unicast flow that brings no media for [`MEDIA_TIMEOUT`] is
//! asked for again, as an AVIO receiver does: its transmitter stopped
//! sending, or restarted under the same name and forgot the flow, which
//! mDNS need not show (the caller reports media with
//! [`Receiver::note_media`]).
//!
//! A channel in one of its device's multicast flows (chan TXT
//! `b.<flow>=<slot>`, the flow's bund TXT) is received from that flow
//! instead, with no request: the caller joins the flow's group. An AVIO
//! receiver does the same, moving a unicast subscription to a multicast
//! flow when one appears and back when it goes (`docs/protocol-facts.md`
//! section 2).

use alloc::collections::VecDeque;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use crate::flow::{self, Allocate, AllocateReply, Endpoint, StopRequest};
use crate::media::{self, Encoding};
use crate::transmit;

/// Subscription status codes a 0x3000 page shows [na]
/// `subscription_status.rs`.
pub mod subscription {
    /// Not routed.
    pub const NONE: u16 = 0x0000;
    /// Routed, the transmitting channel not found (yet).
    pub const UNRESOLVED: u16 = 0x0001;
    /// Found; the flow is being set up.
    pub const IN_PROGRESS: u16 = 0x0008;
    /// Receiving, unicast.
    pub const DYNAMIC: u16 = 0x0009;
    /// Receiving, multicast.
    pub const STATIC: u16 = 0x000A;
    /// The transmitter did not answer.
    pub const NO_CONNECTION: u16 = 0x000F;
    /// The transmitting channel is at another sample rate: not asked for
    /// (`docs/protocol-facts.md` section 4, "A flow at another sample
    /// rate").
    pub const CHANNEL_FORMAT: u16 = 0x0010;
    /// No free media port here.
    pub const NO_RX: u16 = 0x0012;
    /// The transmitter refused the flow.
    pub const TX_FAIL: u16 = 0x0015;
    /// The transmitter's access control does not allow this receiver: what
    /// an Audinate receiver shows when Dante Via answers
    /// [`crate::flow::status::ACCESS_DENIED`] (`docs/protocol-facts.md`
    /// section 4, "Dante Via's access control").
    pub const TX_ACCESS_CONTROL_DENIED: u16 = 0x0060;

    /// The status a receive channel shows when the transmitter answers its
    /// flow request with result `code`, a failure.
    pub const fn refused(code: u16) -> u16 {
        match code {
            crate::flow::status::ACCESS_DENIED => TX_ACCESS_CONTROL_DENIED,
            _ => TX_FAIL,
        }
    }

    /// How a controller shows a subscription status
    /// (`docs/protocol-facts.md` section 3, the table after "Subscription
    /// status codes").
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Description {
        /// netaudio's identifier, as `DYNAMIC`; `unknown` for a code it
        /// does not know.
        pub identifier: &'static str,
        /// `ok`, `progress`, `none`, `warning` or `error`.
        pub severity: &'static str,
        /// The text to show.
        pub label: &'static str,
    }

    const fn d(
        identifier: &'static str,
        severity: &'static str,
        label: &'static str,
    ) -> Description {
        Description {
            identifier,
            severity,
            label,
        }
    }

    const UNKNOWN: Description = d("unknown", "warning", "Unknown subscription status");

    /// Describes subscription status `code` (rx record offset 14), with
    /// the rx status word `rx_status` (offset 12: available interfaces,
    /// then asserted ones), which only code 0x0001 depends on.
    pub fn describe(code: u16, rx_status: u16) -> Description {
        match code {
            0x0000 => d("NONE", "none", "Not subscribed"),
            0x0001 => match rx_status {
                0x0101 => d("DYNAMIC", "ok", "Subscribed (unicast)"),
                0x0000 => d("UNRESOLVED", "error", "Unresolved"),
                _ => UNKNOWN,
            },
            0x0002 => d("RESOLVED", "progress", "Resolved"),
            0x0003 => d("RESOLVE_FAIL", "error", "Resolve failed"),
            0x0004 => d("SUBSCRIBE_SELF", "ok", "Subscribed (self)"),
            0x0005 => d("RESOLVED_NONE", "error", "Source not present"),
            0x0007 => d("IDLE", "none", "Idle"),
            0x0008 => d("IN_PROGRESS", "progress", "Establishing flow"),
            0x0009 => d("DYNAMIC", "ok", "Subscribed (unicast)"),
            0x000A => d("STATIC", "ok", "Subscribed (multicast)"),
            0x000E => d("MANUAL", "ok", "Manually configured"),
            0x000F => d("NO_CONNECTION", "error", "No connection"),
            0x0010 => d("CHANNEL_FORMAT", "error", "Channel format mismatch"),
            0x0011 => d("BUNDLE_FORMAT", "error", "Multicast flow format mismatch"),
            0x0012 => d("NO_RX", "error", "No more flows (Rx)"),
            0x0013 => d("RX_FAIL", "error", "Receiver setup failed"),
            0x0014 => d("NO_TX", "error", "No more flows (Tx)"),
            0x0015 => d("TX_FAIL", "error", "Transmitter setup failed"),
            0x0016 => d("QOS_FAIL_RX", "error", "Rx bandwidth exceeded"),
            0x0017 => d("QOS_FAIL_TX", "error", "Tx bandwidth exceeded"),
            0x0018 => d(
                "TX_REJECTED_ADDR",
                "error",
                "Address rejected by transmitter",
            ),
            0x0019 => d("INVALID_MSG", "error", "Request rejected by transmitter"),
            0x001A => d("CHANNEL_LATENCY", "error", "Incorrect channel latencies"),
            0x001B => d("CLOCK_DOMAIN", "error", "Clock domain mismatch"),
            0x001C => d("UNSUPPORTED", "error", "Unsupported feature"),
            0x001D => d("RX_LINK_DOWN", "error", "Receiver link down"),
            0x001E => d("TX_LINK_DOWN", "error", "Transmitter link down"),
            0x001F => d("DYNAMIC_PROTOCOL", "error", "Dynamic protocol"),
            0x0020 => d("INVALID_CHANNEL", "error", "Invalid channel"),
            0x0021 => d("TX_SCHEDULER_FAILURE", "error", "Tx scheduler failure"),
            0x0022 => d(
                "SUBSCRIBE_SELF_POLICY",
                "error",
                "Self-subscription not allowed",
            ),
            0x0023 => d("TX_NOT_READY", "warning", "External transmitter not ready"),
            0x0024 => d("RX_NOT_READY", "warning", "External receiver not ready"),
            0x0025 => d(
                "TX_FANOUT_LIMIT_REACHED",
                "error",
                "No more unicast flows (Tx)",
            ),
            0x0026 => d(
                "TX_CHANNEL_ENCRYPTED",
                "error",
                "Encryption unsupported (Rx)",
            ),
            0x0027 => error("TX_RESPONSE_UNEXPECTED"),
            0x0040 => error("TEMPLATE_MISMATCH_DEVICE"),
            0x0041 => error("TEMPLATE_MISMATCH_FORMAT"),
            0x0042 => error("TEMPLATE_MISSING_CHANNEL"),
            0x0043 => error("TEMPLATE_MISMATCH_CONFIG"),
            0x0044 => error("TEMPLATE_FULL"),
            0x0045 => error("RX_UNSUPPORTED_SUB_MODE"),
            0x0046 => error("TX_UNSUPPORTED_SUB_MODE"),
            0x0060 => error("TX_ACCESS_CONTROL_DENIED"),
            0x0061 => error("TX_ACCESS_CONTROL_PENDING"),
            0x0070 => error("HDCP_NEGOTIATION_FAILED"),
            0x0071 => error("RX_ENCRYPTION_UNSUPPORTED"),
            0x0072 => error("RX_TRANSPORT_UNSUPPORTED"),
            0x00FF => error("SYSTEM_FAIL"),
            _ => UNKNOWN,
        }
    }

    /// An error with no text but its identifier.
    const fn error(identifier: &'static str) -> Description {
        d(identifier, "error", identifier)
    }
}

/// How long to wait for a reply before asking again, ms.
pub const REPLY_TIMEOUT: u64 = 1_000;
/// How many times to ask before giving up for a while.
pub const TRIES: u8 = 3;
/// How long to wait after a refusal or silence, ms (released Virgil retries
/// a refused flow every 14 to 16 s [vcap]).
pub const RETRY: u64 = 15_000;
/// How long routes must stay unchanged before flows are planned, ms, so a
/// controller routing a few channels at a time gets one flow, not one per
/// step (released Virgil changed its first flow 0.49 s after asking [vcap]).
pub const SETTLE: u64 = 250;
/// Requests given up while unanswered whose late success still needs a stop.
const ABANDONED: usize = 32;
/// How long a running unicast flow may bring no media before it is asked
/// for again, ms: AVIO-DAO2 sent a new 0x0100 for the same channels about
/// every 5 s while no media came (`docs/protocol-facts.md` section 7,
/// Virgil check 3).
pub const MEDIA_TIMEOUT: u64 = 5_000;

/// How this device receives.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    /// Receive channels.
    pub channels: u16,
    /// Our device name, sent as the host name in requests.
    pub host_name: String,
    /// Our address, where media should go.
    pub address: [u8; 4],
    /// Sample rate, Hz.
    pub sample_rate: u32,
    /// Sample width.
    pub encoding: Encoding,
    /// Frames per packet to ask for when the transmitter advertises none
    /// that fits (released Virgil asks 32 [vcap]).
    pub frames_per_packet: u16,
    /// Most channels in one flow (released Virgil asks 8 [vcap]).
    pub slots: u16,
    /// The media ports bound for flows, one flow each.
    pub ports: Vec<u16>,
    /// The port multicast flows can be received on (the caller's sockets
    /// for joining groups are bound to it), and how many groups those
    /// sockets can join. A channel in a multicast flow on another port, or
    /// past that many groups, is asked for by unicast.
    pub multicast_port: u16,
    pub multicast_groups: u16,
}

/// Where a transmit channel is, as mDNS found it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Location {
    /// The device's address.
    pub address: [u8; 4],
    /// Its flow-control port (the chan SRV port).
    pub port: u16,
    /// The channel's number on the device (the chan TXT `id`).
    pub channel: u16,
    /// The transmitter's frames per packet, the default of its chan TXT
    /// `fpp`, when it advertises one: an Audinate AVIO advertises `16,16`
    /// and sends 16 whatever is asked (`docs/protocol-facts.md` section 4).
    pub frames_per_packet: Option<u16>,
    /// The channel's sample rate, its chan TXT `rate`, when it advertises
    /// one. A channel at another rate than ours is not asked for, as a
    /// Dante receiver does not ask (`docs/protocol-facts.md` section 4).
    pub sample_rate: Option<u32>,
    /// The device's multicast flow the channel is in, when its chan TXT
    /// names one and the flow's bund TXT is known.
    pub multicast: Option<Multicast>,
}

/// A transmitter's multicast flow that carries a channel: the channel's
/// `b.<flow>=<slot>` key and the flow's bund TXT.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Multicast {
    /// The flow's number on the transmitter.
    pub flow: u16,
    /// The channel's slot in it, 1-based.
    pub slot: u16,
    /// Its slots (`nchan`).
    pub slots: u16,
    /// The group and port it is sent to (`a.0`, `p.0`).
    pub group: [u8; 4],
    pub port: u16,
    /// Frames per packet (`fpp`).
    pub frames_per_packet: u16,
    /// Sample rate and bits per sample (`rate`, `enc`).
    pub sample_rate: u32,
    pub bits: u8,
}

/// Where a flow is in its setup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// Asked; waiting for the reply to `sequence`.
    Asking {
        /// Sequence number of the request.
        sequence: u16,
        /// When it was sent.
        sent: u64,
        /// How many times it was sent.
        tries: u8,
    },
    /// Allocated: the transmitter's handle (flow id, generation).
    Running(u16, u32),
    /// Refused or unanswered; ask again at the given time.
    Waiting(u64),
    /// A multicast flow: nothing to ask; the caller joins its group.
    Joined,
}

/// A flow this device asked a transmitter for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Flow {
    /// The transmitting device.
    pub device: String,
    /// Its address.
    pub address: [u8; 4],
    /// Its flow-control port.
    pub control_port: u16,
    /// The transmit channel in each slot (0 where a multicast flow
    /// carries a channel not routed here).
    pub slots: Vec<u16>,
    /// Our receive channel (1-based) for each slot; 0 drops the slot.
    pub rx: Vec<u16>,
    /// Our media port for this flow; a multicast flow's own port.
    pub port: u16,
    /// A multicast flow's group, which the caller joins.
    pub group: Option<[u8; 4]>,
    /// Frames per packet asked for: the transmitter's, when it advertises
    /// a number a flow of [`Config::slots`] slots can carry, else
    /// [`Config::frames_per_packet`].
    pub frames_per_packet: u16,
    /// Our name for the flow (`<n>_0`, as Virgil names its flows [vcap]).
    pub name: String,
    /// Where it is.
    pub state: State,
    /// The result code of the transmitter's last refusal, until it sets the
    /// flow up: a new code is reported once ([`Receiver::pop_refusal`]).
    pub refused: Option<u16>,
}

/// A transmitter refused a flow ([`Receiver::pop_refusal`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    /// The transmitting device.
    pub device: String,
    /// Its address.
    pub address: [u8; 4],
    /// Our receive channels (1-based) the flow was for.
    pub rx: Vec<u16>,
    /// The transmitter's result code ([`crate::flow::status`]).
    pub code: u16,
}

/// Refusals kept for [`Receiver::pop_refusal`]; the oldest go first.
const REFUSALS: usize = 16;

/// The flows this device receives.
#[derive(Clone, Debug)]
pub struct Receiver {
    config: Config,
    routes: Vec<Option<(String, String)>>,
    locations: Vec<(String, String, Location)>,
    flows: Vec<Flow>,
    status: Vec<u16>,
    sequence: u16,
    /// Route and location changes so far, those planned, and when the last
    /// one was first seen by [`Receiver::poll`].
    edits: u64,
    planned: u64,
    seen: (u64, u64),
    /// A multicast flow a channel was received from is gone: plan at
    /// once, without [`SETTLE`] (its audio has stopped; an AVIO asked for
    /// unicast 5 ms after the goodbyes, `docs/protocol-facts.md` section 2).
    urgent: bool,
    /// Requests of flows no longer wanted: transmitter address and
    /// flow-control port, sequence.
    abandoned: VecDeque<([u8; 4], u16, u16)>,
    /// Where the next flow's port search starts, so a port is not reused
    /// at once (a stale stream could still be arriving there).
    next_port: usize,
    out: VecDeque<([u8; 4], u16, Vec<u8>)>,
    changed: bool,
    /// What [`Receiver::note_media`] last saw for each running unicast
    /// flow: its port, its packet count, and since when that count has not
    /// moved. A flow starts again with no entry when it starts running.
    heard: Vec<(u16, u64, u64)>,
    refusals: VecDeque<Refusal>,
}

fn same(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

impl Receiver {
    /// No routes yet.
    pub fn new(config: Config) -> Self {
        let n = usize::from(config.channels);
        Receiver {
            config,
            routes: alloc::vec![None; n],
            locations: Vec::new(),
            flows: Vec::new(),
            status: alloc::vec![subscription::NONE; n],
            sequence: 0,
            edits: 0,
            planned: 0,
            seen: (0, 0),
            urgent: false,
            abandoned: VecDeque::new(),
            next_port: 0,
            out: VecDeque::new(),
            changed: false,
            heard: Vec::new(),
            refusals: VecDeque::new(),
        }
    }

    /// The flows.
    pub fn flows(&self) -> &[Flow] {
        &self.flows
    }

    /// The subscription status of receive channel `n` (1-based).
    pub fn status(&self, n: u16) -> u16 {
        self.status
            .get(usize::from(n).wrapping_sub(1))
            .copied()
            .unwrap_or(subscription::NONE)
    }

    /// Whether the flows changed since the last call (for the audio thread).
    pub fn take_changed(&mut self) -> bool {
        core::mem::take(&mut self.changed)
    }

    /// Routes receive channel `n` (1-based) to `channel`@`device`, or
    /// clears it.
    pub fn set_route(&mut self, n: u16, source: Option<(&str, &str)>) {
        let Some(route) = self.routes.get_mut(usize::from(n).wrapping_sub(1)) else {
            return;
        };
        let source = source.map(|(c, d)| (String::from(c), String::from(d)));
        if *route != source {
            *route = source;
            self.edits += 1;
        }
    }

    /// The (channel, device) pairs routed but not yet located.
    pub fn unresolved(&self) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = Vec::new();
        for (channel, device) in self.routes.iter().flatten() {
            let known = self.location(channel, device).is_some();
            let listed = out.iter().any(|(c, d)| same(c, channel) && same(d, device));
            if !known && !listed {
                out.push((channel.clone(), device.clone()));
            }
        }
        out
    }

    /// Records where `channel`@`device` is, or that it is gone.
    pub fn locate(&mut self, channel: &str, device: &str, location: Option<Location>) {
        let i = self
            .locations
            .iter()
            .position(|(c, d, _)| same(c, channel) && same(d, device));
        match (i, location) {
            (Some(i), Some(l)) if self.locations[i].2 == l => return,
            (Some(i), Some(l)) => {
                if self.locations[i].2.multicast.is_some() && l.multicast.is_none() {
                    self.urgent = true;
                }
                self.locations[i].2 = l;
            }
            (Some(i), None) => {
                self.locations.remove(i);
            }
            (None, Some(l)) => self.locations.push((channel.into(), device.into(), l)),
            (None, None) => return,
        }
        self.edits += 1;
    }

    fn location(&self, channel: &str, device: &str) -> Option<Location> {
        self.locations
            .iter()
            .find(|(c, d, _)| same(c, channel) && same(d, device))
            .map(|l| l.2)
    }

    /// The next flow-control request to send: destination address, port,
    /// datagram.
    pub fn pop_transmit(&mut self) -> Option<([u8; 4], u16, Vec<u8>)> {
        self.out.pop_front()
    }

    /// When [`Receiver::poll`] next has something to do.
    pub fn next_timeout(&self) -> Option<u64> {
        let settle = (self.edits != self.planned)
            .then_some(self.seen.1 + if self.urgent { 0 } else { SETTLE });
        self.flows
            .iter()
            .filter_map(|f| match f.state {
                State::Asking { sent, .. } => Some(sent + REPLY_TIMEOUT),
                State::Waiting(at) => Some(at),
                State::Running(..) | State::Joined => None,
            })
            .chain(settle)
            .min()
    }

    /// Plans flows after route or location changes, and asks again where
    /// replies are overdue or a retry is due.
    pub fn poll(&mut self, now: u64) {
        if self.edits != self.seen.0 {
            self.seen = (self.edits, now);
        }
        if self.edits != self.planned && (self.urgent || now >= self.seen.1 + SETTLE) {
            self.planned = self.edits;
            self.urgent = false;
            self.plan(now);
        }
        for i in 0..self.flows.len() {
            match self.flows[i].state {
                State::Asking { sent, tries, .. } if now >= sent + REPLY_TIMEOUT => {
                    if tries >= TRIES {
                        self.flows[i].state = State::Waiting(now + RETRY);
                        self.set_status(i, subscription::NO_CONNECTION);
                    } else {
                        self.ask(i, now, tries + 1);
                    }
                }
                State::Waiting(at) if now >= at => self.ask(i, now, 1),
                _ => {}
            }
        }
    }

    /// Notes that our media `port` has brought `count` packets so far (a
    /// running total, read at any pace). A running unicast flow on it whose
    /// count has not moved for [`MEDIA_TIMEOUT`] is asked for again at
    /// once: a new 0x0100 for the same channels, as an AVIO does. The old
    /// flow is not stopped: a transmitter that restarted may have given its
    /// handle to another flow since, and one that did not ends it when our
    /// keepalives stop (they go only where media comes from).
    pub fn note_media(&mut self, port: u16, count: u64, now: u64) {
        let Some(i) = self.flows.iter().position(|f| {
            f.port == port && f.group.is_none() && matches!(f.state, State::Running(..))
        }) else {
            return;
        };
        let k = self.heard.iter().position(|h| h.0 == port);
        match k {
            Some(k) if self.heard[k].1 == count => {
                if now.saturating_sub(self.heard[k].2) >= MEDIA_TIMEOUT {
                    self.heard.swap_remove(k);
                    self.ask(i, now, 1);
                    self.changed = true;
                }
            }
            Some(k) => self.heard[k] = (port, count, now),
            None => self.heard.push((port, count, now)),
        }
    }

    /// Whether the transmitting channel at `location` advertises another
    /// sample rate than ours.
    fn other_rate(&self, location: &Location) -> bool {
        location
            .sample_rate
            .is_some_and(|rate| rate != self.config.sample_rate)
    }

    /// Whether this device can receive multicast flow `m`: on the port its
    /// sockets are bound to, in our format, the slot within the flow, and
    /// no more slots or frames than a packet the audio thread takes.
    fn receivable(&self, m: &Multicast) -> bool {
        let frame = usize::from(m.slots) * self.config.encoding.bytes();
        self.config.multicast_groups > 0
            && m.port == self.config.multicast_port
            && m.port != 0
            && m.group[0] & 0xF0 == 0xE0
            && m.slot >= 1
            && m.slot <= m.slots
            && m.sample_rate == self.config.sample_rate
            && u32::from(m.bits) == self.config.encoding.bits()
            && m.frames_per_packet >= 1
            && media::HEADER_LEN + usize::from(m.frames_per_packet) * frame <= transmit::MAX_PAYLOAD
    }

    /// The multicast flows wanted: each routed channel in a flow this
    /// device can receive, in the flow's slot, up to
    /// [`Config::multicast_groups`] groups. Returns the flows and which
    /// receive channels they take.
    fn plan_multicast(&self) -> (Vec<Flow>, Vec<bool>) {
        let mut wanted: Vec<Flow> = Vec::new();
        let mut taken = alloc::vec![false; self.routes.len()];
        for (i, route) in self.routes.iter().enumerate() {
            let Some((channel, device)) = route else {
                continue;
            };
            let Some(location) = self.location(channel, device) else {
                continue;
            };
            if self.other_rate(&location) {
                continue;
            }
            let Some(m) = location.multicast.filter(|m| self.receivable(m)) else {
                continue;
            };
            let slot = usize::from(m.slot) - 1;
            let k = match wanted
                .iter()
                .position(|f| f.group == Some(m.group) && f.port == m.port)
            {
                Some(k) => k,
                None if wanted.len() < usize::from(self.config.multicast_groups) => {
                    wanted.push(Flow {
                        device: device.clone(),
                        address: location.address,
                        control_port: location.port,
                        slots: alloc::vec![0; usize::from(m.slots)],
                        rx: alloc::vec![0; usize::from(m.slots)],
                        port: m.port,
                        group: Some(m.group),
                        frames_per_packet: m.frames_per_packet,
                        name: String::new(),
                        state: State::Joined,
                        refused: None,
                    });
                    wanted.len() - 1
                }
                None => continue,
            };
            let flow = &mut wanted[k];
            // Another device's flow on the same group, or a flow of
            // another size: not this one.
            if !same(&flow.device, device)
                || flow.address != location.address
                || flow.slots.len() != usize::from(m.slots)
                || flow.frames_per_packet != m.frames_per_packet
            {
                continue;
            }
            // One receive channel per slot; a second one routed to the
            // same channel gets a unicast flow.
            if flow.rx[slot] != 0 {
                continue;
            }
            flow.rx[slot] = i as u16 + 1;
            flow.slots[slot] = location.channel;
            taken[i] = true;
        }
        (wanted, taken)
    }

    /// What the flows should be: the multicast flows routed channels are
    /// in ([`Receiver::plan_multicast`]), and per device its other located
    /// channels in slots of up to `slots`. Flows that no longer match are
    /// stopped; missing ones are asked for.
    fn plan(&mut self, now: u64) {
        let (mut wanted, taken) = self.plan_multicast();
        for (i, route) in self.routes.iter().enumerate() {
            let n = i as u16 + 1;
            let Some((channel, device)) = route else {
                continue;
            };
            let Some(location) = self.location(channel, device) else {
                continue;
            };
            if taken[i] || self.other_rate(&location) {
                continue;
            }
            let open = wanted.iter_mut().find(|f| {
                same(&f.device, device)
                    && f.group.is_none()
                    && f.address == location.address
                    && f.slots.len() < usize::from(self.config.slots)
            });
            match open {
                Some(flow) => {
                    flow.slots.push(location.channel);
                    flow.rx.push(n);
                }
                None => wanted.push(Flow {
                    device: device.clone(),
                    address: location.address,
                    control_port: location.port,
                    slots: alloc::vec![location.channel],
                    rx: alloc::vec![n],
                    port: 0,
                    group: None,
                    frames_per_packet: self.frames_per_packet(location.frames_per_packet),
                    name: String::new(),
                    state: State::Waiting(now),
                    refused: None,
                }),
            }
        }

        // Keep the flows that are still wanted as they are; stop the rest.
        let mut kept = Vec::new();
        for flow in core::mem::take(&mut self.flows) {
            let i = wanted.iter().position(|w| {
                same(&w.device, &flow.device)
                    && w.address == flow.address
                    && w.control_port == flow.control_port
                    && w.slots == flow.slots
                    && w.rx == flow.rx
                    && w.frames_per_packet == flow.frames_per_packet
                    && w.group == flow.group
                    && (w.group.is_none() || w.port == flow.port)
            });
            match i {
                Some(i) => {
                    wanted.remove(i);
                    kept.push(flow);
                }
                None => self.stop(&flow),
            }
        }
        self.flows = kept;
        self.changed = true;
        let flows = &self.flows;
        self.heard.retain(|h| {
            flows
                .iter()
                .any(|f| f.port == h.0 && matches!(f.state, State::Running(..)))
        });

        // Statuses: routed and found, or not, or at another rate.
        for (i, route) in self.routes.iter().enumerate() {
            self.status[i] = match route {
                None => subscription::NONE,
                Some((c, d)) => match self.location(c, d) {
                    None => subscription::UNRESOLVED,
                    Some(l) if self.other_rate(&l) => subscription::CHANNEL_FORMAT,
                    Some(_) => self.status[i],
                },
            };
        }

        for mut flow in wanted {
            if flow.group.is_some() {
                self.flows.push(flow);
                self.set_status(self.flows.len() - 1, subscription::STATIC);
                continue;
            }
            let count = self.config.ports.len();
            let free = (0..count).map(|i| (self.next_port + i) % count).find(|&i| {
                self.flows
                    .iter()
                    .all(|f| f.group.is_some() || f.port != self.config.ports[i])
            });
            let Some(index) = free else {
                for &n in &flow.rx {
                    self.status[usize::from(n) - 1] = subscription::NO_RX;
                }
                continue;
            };
            self.next_port = index + 1;
            flow.port = self.config.ports[index];
            flow.name = format!("{}_0", index + 1);
            self.flows.push(flow);
            let i = self.flows.len() - 1;
            self.ask(i, now, 1);
        }
    }

    /// What to ask a transmitter advertising `advertised` for: that, when
    /// it is within what a flow of up to [`Config::slots`] slots can carry
    /// (`ceil(rate × 62.5 µs)` to `min(max, (1472 − 9) / (slots × bytes))`,
    /// the transmitter's own limits in `docs/protocol-facts.md` section 4),
    /// else the configured number.
    fn frames_per_packet(&self, advertised: Option<u16>) -> u16 {
        let minimum = (u64::from(self.config.sample_rate) * 62_500).div_ceil(1_000_000_000);
        let frame = usize::from(self.config.slots.max(1)) * self.config.encoding.bytes();
        let maximum = ((transmit::MAX_PAYLOAD - media::HEADER_LEN) / frame).min(usize::from(
            transmit::max_frames_per_packet(self.config.sample_rate),
        ));
        match advertised {
            Some(f) if u64::from(f) >= minimum.max(1) && usize::from(f) <= maximum => f,
            _ => self.config.frames_per_packet,
        }
    }

    fn set_status(&mut self, flow: usize, status: u16) {
        for &n in &self.flows[flow].rx {
            if let Some(s) = self.status.get_mut(usize::from(n).wrapping_sub(1)) {
                *s = status;
            }
        }
    }

    fn next_sequence(&mut self) -> u16 {
        self.sequence = self.sequence.wrapping_add(1).max(1);
        self.sequence
    }

    fn ask(&mut self, i: usize, now: u64, tries: u8) {
        let sequence = self.next_sequence();
        let flow = &self.flows[i];
        let endpoint = Endpoint::ipv4(self.config.address, flow.port);
        let mut buf = [0u8; flow::MAX_PACKET];
        let request = Allocate {
            sequence,
            host_name: &self.config.host_name,
            flow_name: &flow.name,
            sample_rate: self.config.sample_rate,
            bits: self.config.encoding.bits(),
            frames_per_packet: flow.frames_per_packet,
            slots: &flow.slots,
            endpoints: &[endpoint],
        };
        if let Ok(n) = request.encode(&mut buf) {
            self.out
                .push_back((flow.address, flow.control_port, buf[..n].to_vec()));
        }
        self.flows[i].state = State::Asking {
            sequence,
            sent: now,
            tries,
        };
        self.set_status(i, subscription::IN_PROGRESS);
    }

    fn stop(&mut self, flow: &Flow) {
        match flow.state {
            State::Running(id, generation) => {
                self.send_stop(flow.address, flow.control_port, id, generation)
            }
            // Its reply may still come; stop the flow then.
            State::Asking { sequence, .. } => {
                if self.abandoned.len() == ABANDONED {
                    self.abandoned.pop_front();
                }
                self.abandoned
                    .push_back((flow.address, flow.control_port, sequence));
            }
            State::Waiting(_) | State::Joined => {}
        }
    }

    fn send_stop(&mut self, address: [u8; 4], port: u16, id: u16, generation: u32) {
        let sequence = self.next_sequence();
        let mut buf = [0u8; 16];
        if let Ok(n) = StopRequest::encode(&mut buf, sequence, id, generation) {
            self.out.push_back((address, port, buf[..n].to_vec()));
        }
    }

    /// Takes a flow-control reply that came in at `now` from `address`.
    /// Returns whether it answered one of our requests.
    pub fn on_reply(&mut self, now: u64, address: [u8; 4], datagram: &[u8]) -> bool {
        let Ok(reply) = AllocateReply::parse(datagram) else {
            return false;
        };
        let i = self.flows.iter().position(|f| {
            f.address == address
                && matches!(f.state, State::Asking { sequence, .. } if sequence == reply.header.sequence)
        });
        let Some(i) = i else {
            // A reply to a request given up: stop what it set up.
            let sequence = reply.header.sequence;
            let Some(k) = self
                .abandoned
                .iter()
                .position(|a| a.0 == address && a.2 == sequence)
            else {
                return false;
            };
            let Some((address, port, _)) = self.abandoned.remove(k) else {
                return false;
            };
            if let Some((id, generation)) = reply.handle {
                self.send_stop(address, port, id, generation);
            }
            return true;
        };
        match reply.handle {
            Some((id, generation)) => {
                self.flows[i].state = State::Running(id, generation);
                self.flows[i].refused = None;
                let port = self.flows[i].port;
                self.heard.retain(|h| h.0 != port);
                self.set_status(i, subscription::DYNAMIC);
            }
            None => {
                let code = reply.header.status;
                let flow = &mut self.flows[i];
                flow.state = State::Waiting(now + RETRY);
                if flow.refused != Some(code) {
                    flow.refused = Some(code);
                    if self.refusals.len() == REFUSALS {
                        self.refusals.pop_front();
                    }
                    self.refusals.push_back(Refusal {
                        device: flow.device.clone(),
                        address: flow.address,
                        rx: flow.rx.iter().copied().filter(|&n| n != 0).collect(),
                        code,
                    });
                }
                self.set_status(i, subscription::refused(code));
            }
        }
        self.changed = true;
        true
    }

    /// The next refusal not yet taken: each flow's once per result code, so
    /// a transmitter that keeps refusing is reported once (for the log).
    pub fn pop_refusal(&mut self) -> Option<Refusal> {
        self.refusals.pop_front()
    }

    /// Stops every flow (on shutdown).
    pub fn clear(&mut self) {
        for flow in core::mem::take(&mut self.flows) {
            self.stop(&flow);
        }
        self.changed = true;
    }
}

#[cfg(test)]
mod tests;
