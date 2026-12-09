//! PTPv1 (IEEE 1588-2002): parse the four messages Dante devices send,
//! follow a leader (build our Delay_Req and estimate the leader's clock
//! against the caller's monotonic clock), or lead ([`Lead`])
//! (`docs/protocol-facts.md` section 6).
//!
//! Sans-IO: the caller hands in every message with the monotonic time (ns)
//! it arrived, asks [`Follower::poll_delay_req`] right before it sends, and
//! reads the estimate as `ptp = t + shift + (t - at) * rate`, the model
//! `vg_dante_set_clock` publishes.
//!
//! The estimate takes the largest `t1 - t2` of every second (a late receive
//! time only makes it smaller), fits a line through the last 32 of those,
//! drops seconds far below the line, fits again and raises the line to run
//! along the top of the points. The path delay is half
//! the smallest `(t4 - t3) - (t1 - t2)` of the last 16 Delay_Req, with
//! `t1 - t2` read off the line at `t3`.

use crate::wire::{u16_at, u32_at};
use crate::Error;

mod lead;
pub use lead::{
    write_delay_resp, write_follow_up, write_sync, Lead, LeadStats, LEADER_STRATUM,
    SYNC_INTERVAL_LOG,
};

/// Where every message goes [cap].
pub const ADDRESS: [u8; 4] = [224, 0, 1, 129];
/// Sync and Delay_Req [std].
pub const EVENT_PORT: u16 = 319;
/// Follow_Up and Delay_Resp [std].
pub const GENERAL_PORT: u16 = 320;
/// The only subdomain seen [cap] [vcap].
pub const SUBDOMAIN: &[u8] = b"_DFLT";

/// Header length [std].
pub const HEADER_LEN: usize = 40;
/// Sync and Delay_Req length [std].
pub const SYNC_LEN: usize = 124;
/// Follow_Up length [std].
pub const FOLLOW_UP_LEN: usize = 52;
/// Delay_Resp length [std].
pub const DELAY_RESP_LEN: usize = 60;

const SYNC: u8 = 0;
const DELAY_REQ: u8 = 1;
const FOLLOW_UP: u8 = 2;
const DELAY_RESP: u8 = 3;
/// The flag that says a Follow_Up carries the precise time [std].
const ASSIST: u16 = 0x08;

const NS: i64 = 1_000_000_000;
/// One point of the line per second of the monotonic clock.
const BUCKET: i64 = NS;
/// Points the line is fitted through.
const POINTS: usize = 32;
/// Path delays kept.
const DELAYS: usize = 16;
/// Points below the line by more than this are dropped from the second fit:
/// every Sync of that second arrived late.
const OUTLIER: i64 = 200_000;
/// A point this far off the line is a step of the leader's clock, once three
/// in a row are.
const STEP: i64 = 500_000;
/// Points before the estimate counts as locked.
const LOCK_POINTS: usize = 4;
/// A leader not heard from for this long is gone.
const LEADER_TIMEOUT: i64 = 3 * NS;
/// Released Virgil sends a Delay_Req once a second [cap] [vcap].
const DELAY_REQ_INTERVAL: i64 = NS;
/// No oscillator is off by more than this.
const MAX_RATE: f64 = 500e-6;
/// No LAN path is longer than this.
const MAX_DELAY: i64 = 10_000_000;

/// A port identity: the sender's uuid (its MAC) and port number.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PortId {
    /// sourceUuid.
    pub uuid: [u8; 6],
    /// sourcePortId.
    pub port: u16,
}

/// The header fields a follower uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    /// NUL-padded subdomain.
    pub subdomain: [u8; 16],
    /// Who sent it.
    pub source: PortId,
    /// sequenceId.
    pub sequence: u16,
    /// flags.
    pub flags: u16,
}

/// The grandmaster fields of a Sync or Delay_Req.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Grandmaster {
    /// grandmasterCommunicationTechnology.
    pub technology: u8,
    /// grandmasterClockUuid.
    pub uuid: [u8; 6],
    /// grandmasterPortId.
    pub port: u16,
    /// grandmasterSequenceId.
    pub sequence: u16,
    /// grandmasterClockStratum.
    pub stratum: u8,
    /// grandmasterClockIdentifier.
    pub identifier: [u8; 4],
    /// grandmasterClockVariance.
    pub variance: i16,
    /// grandmasterPreferred.
    pub preferred: bool,
    /// grandmasterIsBoundaryClock.
    pub boundary: bool,
}

/// What a message carries beyond its header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Body {
    /// Sync: its origin time, ns of PTP time.
    Sync {
        /// originTimestamp.
        origin: i64,
        /// The grandmaster fields.
        grandmaster: Grandmaster,
        /// syncInterval, log2 seconds.
        interval: i8,
    },
    /// Delay_Req.
    DelayReq {
        /// originTimestamp.
        origin: i64,
        /// parentUuid and parentPortField: the leader it is for.
        parent: PortId,
    },
    /// Follow_Up: the precise origin time of an earlier Sync.
    FollowUp {
        /// associatedSequenceId: the Sync's sequence.
        associated: u16,
        /// preciseOriginTimestamp, ns.
        precise: i64,
    },
    /// Delay_Resp: when the leader received someone's Delay_Req.
    DelayResp {
        /// delayReceiptTimestamp, ns.
        receipt: i64,
        /// Who sent the Delay_Req.
        requester: PortId,
        /// Its sequence.
        requester_sequence: u16,
    },
}

/// A parsed message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Message {
    /// The header.
    pub header: Header,
    /// The rest.
    pub body: Body,
}

/// A timestamp (u32 seconds, i32 nanoseconds) at `offset`, in ns.
fn timestamp(packet: &[u8], offset: usize) -> Option<i64> {
    let seconds = i64::from(u32_at(packet, offset)?);
    let nanoseconds = i64::from(u32_at(packet, offset + 4)? as i32);
    Some(seconds * NS + nanoseconds)
}

fn bytes<const N: usize>(packet: &[u8], offset: usize) -> Option<[u8; N]> {
    packet.get(offset..offset + N)?.try_into().ok()
}

fn port_id(packet: &[u8], uuid: usize, port: usize) -> Option<PortId> {
    Some(PortId {
        uuid: bytes(packet, uuid)?,
        port: u16_at(packet, port)?,
    })
}

/// Parses a Sync, Delay_Req, Follow_Up or Delay_Resp. Longer datagrams are
/// read up to the message's length.
pub fn parse(packet: &[u8]) -> Result<Message, Error> {
    if packet.len() < HEADER_LEN {
        return Err(Error::Truncated);
    }
    if u16_at(packet, 0) != Some(1) {
        return Err(Error::WrongKind);
    }
    let header = (|| {
        Some(Header {
            subdomain: bytes(packet, 4)?,
            source: port_id(packet, 22, 28)?,
            sequence: u16_at(packet, 30)?,
            flags: u16_at(packet, 34)?,
        })
    })()
    .ok_or(Error::Truncated)?;
    let control = packet[32];
    let needed = match control {
        SYNC | DELAY_REQ => SYNC_LEN,
        FOLLOW_UP => FOLLOW_UP_LEN,
        DELAY_RESP => DELAY_RESP_LEN,
        _ => return Err(Error::WrongKind),
    };
    if packet.len() < needed {
        return Err(Error::Truncated);
    }
    let body = (|| {
        Some(match control {
            SYNC => Body::Sync {
                origin: timestamp(packet, 40)?,
                grandmaster: Grandmaster {
                    technology: packet[53],
                    uuid: bytes(packet, 54)?,
                    port: u16_at(packet, 60)?,
                    sequence: u16_at(packet, 62)?,
                    stratum: packet[67],
                    identifier: bytes(packet, 68)?,
                    variance: u16_at(packet, 74)? as i16,
                    preferred: packet[77] != 0,
                    boundary: packet[79] != 0,
                },
                interval: packet[83] as i8,
            },
            DELAY_REQ => Body::DelayReq {
                origin: timestamp(packet, 40)?,
                parent: port_id(packet, 102, 110)?,
            },
            FOLLOW_UP => Body::FollowUp {
                associated: u16_at(packet, 42)?,
                precise: timestamp(packet, 44)?,
            },
            _ => Body::DelayResp {
                receipt: timestamp(packet, 40)?,
                requester: port_id(packet, 50, 56)?,
                requester_sequence: u16_at(packet, 58)?,
            },
        })
    })()
    .ok_or(Error::Truncated)?;
    Ok(Message { header, body })
}

/// Whether `subdomain` is `_DFLT`, NUL-padded.
pub fn is_default_subdomain(subdomain: &[u8; 16]) -> bool {
    subdomain.starts_with(SUBDOMAIN) && subdomain[SUBDOMAIN.len()..].iter().all(|&b| b == 0)
}

/// A leader as its Sync describes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Leader {
    /// Who sends the Syncs.
    pub source: PortId,
    /// Its grandmaster fields.
    pub grandmaster: Grandmaster,
    /// Its syncInterval.
    pub interval: i8,
}

impl Leader {
    /// Whether `self` is the better leader: preferred first, then the lower
    /// stratum, the lower variance, the lower uuid and port.
    pub fn better_than(&self, other: &Leader) -> bool {
        let key = |l: &Leader| {
            (
                !l.grandmaster.preferred,
                l.grandmaster.stratum,
                l.grandmaster.variance,
                l.source.uuid,
                l.source.port,
            )
        };
        key(self) < key(other)
    }
}

/// Writes a Delay_Req to `leader` as released Virgil does (`docs/protocol-facts.md`
/// section 6): origin 0, flags 0, the leader's grandmaster fields, stratum 255,
/// syncInterval 127, parent = the leader. Returns its length, 124.
pub fn write_delay_req(
    out: &mut [u8],
    me: PortId,
    sequence: u16,
    leader: &Leader,
) -> Result<usize, Error> {
    let out = out.get_mut(..SYNC_LEN).ok_or(Error::NoSpace)?;
    out.fill(0);
    let g = &leader.grandmaster;
    out[0..2].copy_from_slice(&1u16.to_be_bytes());
    out[2..4].copy_from_slice(&1u16.to_be_bytes());
    out[4..4 + SUBDOMAIN.len()].copy_from_slice(SUBDOMAIN);
    out[20] = 1; // event message
    out[21] = 1; // Ethernet
    out[22..28].copy_from_slice(&me.uuid);
    out[28..30].copy_from_slice(&me.port.to_be_bytes());
    out[30..32].copy_from_slice(&sequence.to_be_bytes());
    out[32] = DELAY_REQ;
    out[53] = g.technology;
    out[54..60].copy_from_slice(&g.uuid);
    out[60..62].copy_from_slice(&g.port.to_be_bytes());
    out[62..64].copy_from_slice(&g.sequence.to_be_bytes());
    out[67] = 255;
    out[68..72].copy_from_slice(&g.identifier);
    out[74..76].copy_from_slice(&g.variance.to_be_bytes());
    out[77] = u8::from(g.preferred);
    out[79] = u8::from(g.boundary);
    out[83] = 127;
    out[86..88].copy_from_slice(&g.variance.to_be_bytes());
    out[95] = 255;
    out[96..100].copy_from_slice(&g.identifier);
    out[101] = 1;
    out[102..108].copy_from_slice(&leader.source.uuid);
    out[110..112].copy_from_slice(&leader.source.port.to_be_bytes());
    Ok(SYNC_LEN)
}

/// The leader's clock against the caller's monotonic clock `t`:
/// `ptp = t + shift + (t - at) * rate`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Clock {
    /// The monotonic time the estimate refers to.
    pub at: i64,
    /// PTP time minus monotonic time at `at`, ns.
    pub shift: i64,
    /// How much faster the leader's clock runs (5e-6 is 5 ppm).
    pub rate: f64,
}

impl Clock {
    /// PTP time, ns, at monotonic time `t`.
    pub fn ptp(&self, t: i64) -> i64 {
        let drift = (t.saturating_sub(self.at) as f64 * self.rate) as i64;
        t.saturating_add(self.shift).saturating_add(drift)
    }
}

/// How far the follower is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// No leader.
    Listening,
    /// Following a leader; fewer than four seconds of Syncs.
    Locking,
    /// Following a leader.
    Locked,
}

/// Counters.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    /// Syncs of the leader used (with their Follow_Up when it has one).
    pub syncs: u64,
    /// Delay_Resp to our Delay_Req.
    pub delay_resps: u64,
    /// Steps of the leader's clock (and leader changes).
    pub steps: u64,
    /// Seconds left out of the line.
    pub outliers: u64,
    /// The last Sync's offset from the line, ns: 0 or below (late receive
    /// times make it smaller).
    pub offset_ns: i64,
    /// The path delay, ns.
    pub delay_ns: i64,
}

#[derive(Clone, Copy, Debug, Default)]
struct Point {
    x: i64,
    y: i64,
}

/// A line `y = y0 + slope * (x - x0)` through `t1 - t2` against `t2`.
#[derive(Clone, Copy, Debug)]
struct Line {
    x0: i64,
    y0: i64,
    slope: f64,
}

impl Line {
    fn at(&self, x: i64) -> i64 {
        let d = (x.saturating_sub(self.x0) as f64 * self.slope) as i64;
        self.y0.saturating_add(d)
    }
}

/// Fits a line through the points `keep` accepts, from `x0` (with `slope`
/// when fewer than two points spread out in x).
fn fit(
    points: &[Point],
    x0: i64,
    y0: i64,
    slope: f64,
    keep: impl Fn(&Point) -> bool,
) -> Option<Line> {
    let (mut n, mut sx, mut sy) = (0.0f64, 0.0f64, 0.0f64);
    for p in points.iter().filter(|p| keep(p)) {
        n += 1.0;
        sx += p.x.saturating_sub(x0) as f64;
        sy += p.y.saturating_sub(y0) as f64;
    }
    if n == 0.0 {
        return None;
    }
    let (mx, my) = (sx / n, sy / n);
    let (mut sxx, mut sxy) = (0.0f64, 0.0f64);
    for p in points.iter().filter(|p| keep(p)) {
        let dx = p.x.saturating_sub(x0) as f64 - mx;
        let dy = p.y.saturating_sub(y0) as f64 - my;
        sxx += dx * dx;
        sxy += dx * dy;
    }
    // Points closer than about a third of a second keep the old slope.
    let slope = if sxx > 1e17 { sxy / sxx } else { slope };
    let slope = if slope > MAX_RATE {
        MAX_RATE
    } else if slope < -MAX_RATE {
        -MAX_RATE
    } else if slope.is_nan() {
        0.0
    } else {
        slope
    };
    Some(Line {
        x0,
        y0: y0.saturating_add((my - slope * mx) as i64),
        slope,
    })
}

/// Raises `line` by the mean of the top quarter of the points' distances
/// above it: a fit runs through the middle of the points, the leader's clock
/// along their top, since lag only ever pushes a point down.
fn lift(points: &[Point], line: Line) -> Line {
    let mut above = [0i64; POINTS];
    let mut n = 0;
    for p in points {
        let r = p.y.saturating_sub(line.at(p.x));
        if r >= -OUTLIER && n < POINTS {
            above[n] = r;
            n += 1;
        }
    }
    if n == 0 {
        return line;
    }
    let above = &mut above[..n];
    above.sort_unstable();
    let top = (n / 4).max(1);
    let sum: i128 = above[n - top..].iter().map(|&r| i128::from(r)).sum();
    let lift = (sum / top as i128) as i64;
    Line {
        y0: line.y0.saturating_add(lift),
        ..line
    }
}

#[derive(Clone, Copy, Debug)]
struct Candidate {
    leader: Leader,
    seen: i64,
}

/// A PTPv1 follower. Feed it every message on both ports with
/// [`Follower::on_packet`]; ask [`Follower::poll_delay_req`] for the Delay_Req
/// to send; read [`Follower::clock`].
#[derive(Clone, Debug)]
pub struct Follower {
    me: PortId,
    own: Option<Leader>,
    candidates: [Option<Candidate>; 4],
    leader: Option<Candidate>,
    sync: Option<(u16, i64)>,
    follow_up: Option<(u16, i64)>,
    open: Option<(i64, Point)>,
    points: [Point; POINTS],
    count: usize,
    next_point: usize,
    line: Option<Line>,
    off_line: u8,
    delays: [i64; DELAYS],
    delay_count: usize,
    delay_next: usize,
    pending: Option<(u16, i64)>,
    sequence: u16,
    next_delay_req: i64,
    clock: Option<Clock>,
    state: State,
    stats: Stats,
}

impl Follower {
    /// A follower whose Delay_Req go out as `me` (uuid = our MAC, port 1).
    pub fn new(me: PortId) -> Self {
        Follower {
            me,
            own: None,
            candidates: [None; 4],
            leader: None,
            sync: None,
            follow_up: None,
            open: None,
            points: [Point::default(); POINTS],
            count: 0,
            next_point: 0,
            line: None,
            off_line: 0,
            delays: [0; DELAYS],
            delay_count: 0,
            delay_next: 0,
            pending: None,
            sequence: 0,
            next_delay_req: 0,
            clock: None,
            state: State::Listening,
            stats: Stats::default(),
        }
    }

    /// Follows only leaders better than `own` (our own leader fields while
    /// we can lead, [`Lead::leader`]), or any leader when `None`. A worse
    /// leader being followed is dropped at once.
    pub fn set_own(&mut self, own: Option<Leader>) {
        self.own = own;
        let worse = |c: &Candidate| own.is_some_and(|o| !c.leader.better_than(&o));
        for slot in &mut self.candidates {
            if slot.as_ref().is_some_and(worse) {
                *slot = None;
            }
        }
        if self.leader.as_ref().is_some_and(worse) {
            self.leader = None;
            self.state = State::Listening;
        }
    }

    /// The estimate, once there is one. It is kept when the leader goes.
    pub fn clock(&self) -> Option<Clock> {
        self.clock
    }

    /// How far the follower is.
    pub fn state(&self) -> State {
        self.state
    }

    /// The leader followed, if any.
    pub fn leader(&self) -> Option<Leader> {
        self.leader.map(|c| c.leader)
    }

    /// Counters.
    pub fn stats(&self) -> Stats {
        self.stats
    }

    /// Takes a message that arrived at monotonic time `now`, on either port.
    /// Returns whether the clock estimate changed.
    pub fn on_packet(&mut self, now: i64, packet: &[u8]) -> bool {
        self.expire(now);
        let Ok(message) = parse(packet) else {
            return false;
        };
        let h = message.header;
        if !is_default_subdomain(&h.subdomain) || h.source == self.me {
            return false;
        }
        match message.body {
            Body::Sync {
                origin,
                grandmaster,
                interval,
            } => {
                let leader = Leader {
                    source: h.source,
                    grandmaster,
                    interval,
                };
                self.candidate(now, leader);
                if self.leader.map(|c| c.leader.source) != Some(h.source) {
                    return false;
                }
                if h.flags & ASSIST == 0 {
                    return self.sample(origin, now);
                }
                self.sync = Some((h.sequence, now));
                self.pair()
            }
            Body::FollowUp {
                associated,
                precise,
            } if self.is_leader(h.source) => {
                self.follow_up = Some((associated, precise));
                self.pair()
            }
            Body::DelayResp {
                receipt,
                requester,
                requester_sequence,
            } if self.is_leader(h.source) && requester == self.me => match self.pending {
                Some((sequence, sent)) if sequence == requester_sequence => {
                    self.pending = None;
                    self.delay(sent, receipt)
                }
                _ => false,
            },
            _ => false,
        }
    }

    /// The Delay_Req to send now, if one is due: written to `out`, with its
    /// length. Call it right before sending: `now` is taken as its send time.
    pub fn poll_delay_req(&mut self, now: i64, out: &mut [u8]) -> Option<usize> {
        self.expire(now);
        let leader = self.leader?.leader;
        if self.clock.is_none() || now < self.next_delay_req {
            return None;
        }
        self.sequence = self.sequence.wrapping_add(1);
        let n = write_delay_req(out, self.me, self.sequence, &leader).ok()?;
        self.pending = Some((self.sequence, now));
        self.next_delay_req = now.saturating_add(DELAY_REQ_INTERVAL);
        Some(n)
    }

    /// When the next Delay_Req is due, if there is a leader.
    pub fn next_delay_req(&self) -> Option<i64> {
        self.leader.map(|_| self.next_delay_req)
    }

    fn is_leader(&self, source: PortId) -> bool {
        self.leader.map(|c| c.leader.source) == Some(source)
    }

    /// Forgets a leader not heard from for [`LEADER_TIMEOUT`].
    fn expire(&mut self, now: i64) {
        for slot in &mut self.candidates {
            if slot.is_some_and(|c| now.saturating_sub(c.seen) > LEADER_TIMEOUT) {
                *slot = None;
            }
        }
        if self
            .leader
            .is_some_and(|c| now.saturating_sub(c.seen) > LEADER_TIMEOUT)
        {
            self.leader = None;
            self.state = State::Listening;
        }
    }

    /// Notes a Sync's sender and follows the best one heard from.
    fn candidate(&mut self, now: i64, leader: Leader) {
        if self.own.is_some_and(|o| !leader.better_than(&o)) {
            return;
        }
        let slot = self
            .candidates
            .iter()
            .position(|c| c.is_some_and(|c| c.leader.source == leader.source))
            .or_else(|| self.candidates.iter().position(Option::is_none))
            .unwrap_or_else(|| {
                // Replace the one heard from longest ago.
                let mut oldest = 0;
                for (i, c) in self.candidates.iter().enumerate() {
                    if let (Some(c), Some(o)) = (c, &self.candidates[oldest]) {
                        if c.seen < o.seen {
                            oldest = i;
                        }
                    }
                }
                oldest
            });
        self.candidates[slot] = Some(Candidate { leader, seen: now });
        let mut best: Option<Candidate> = None;
        for c in self.candidates.iter().flatten() {
            if best.map_or(true, |b| c.leader.better_than(&b.leader)) {
                best = Some(*c);
            }
        }
        let Some(best) = best else { return };
        if self.is_leader(best.leader.source) {
            self.leader = Some(best);
        } else {
            self.follow(best);
        }
    }

    /// Starts following `leader`: everything learned about the last one goes.
    fn follow(&mut self, leader: Candidate) {
        if self.leader.is_some() || self.count > 0 {
            self.stats.steps += 1;
        }
        self.leader = Some(leader);
        self.sync = None;
        self.follow_up = None;
        self.restart();
        self.pending = None;
        self.next_delay_req = leader.seen;
        self.state = State::Locking;
    }

    /// Drops the line and the delays, keeping the clock until a new sample.
    fn restart(&mut self) {
        self.open = None;
        self.count = 0;
        self.next_point = 0;
        self.line = None;
        self.off_line = 0;
        self.delay_count = 0;
        self.stats.delay_ns = 0;
    }

    /// A Sync and its Follow_Up with the same sequence make a sample.
    fn pair(&mut self) -> bool {
        match (self.sync, self.follow_up) {
            (Some((s, t2)), Some((f, t1))) if s == f => {
                self.sync = None;
                self.follow_up = None;
                self.sample(t1, t2)
            }
            _ => false,
        }
    }

    /// One Sync: sent at PTP time `t1`, arrived at monotonic `t2`.
    fn sample(&mut self, t1: i64, t2: i64) -> bool {
        self.stats.syncs += 1;
        let a = t1.saturating_sub(t2);
        if let Some(line) = self.line {
            self.stats.offset_ns = a.saturating_sub(line.at(t2));
        }
        let index = t2.div_euclid(BUCKET);
        let mut changed = false;
        match self.open {
            Some((open, point)) if open != index => {
                changed = self.close(point);
                self.open = Some((index, Point { x: t2, y: a }));
            }
            Some((_, point)) if a <= point.y => {}
            _ => self.open = Some((index, Point { x: t2, y: a })),
        }
        if self.clock.is_none() || (self.count == 0 && self.line.is_none() && !changed) {
            // Until the first second closes: this Sync alone.
            self.clock = Some(Clock {
                at: t2,
                shift: a.saturating_add(self.stats.delay_ns),
                rate: self.clock.map_or(0.0, |c| c.rate),
            });
            changed = true;
        }
        changed
    }

    /// Adds a finished second to the line, or counts it as off the line.
    fn close(&mut self, point: Point) -> bool {
        if let Some(line) = self.line {
            let off = point.y.saturating_sub(line.at(point.x));
            if !(-STEP..=STEP).contains(&off) {
                self.off_line += 1;
                if self.off_line < 3 {
                    self.stats.outliers += 1;
                    return false;
                }
                // Three seconds in a row: the leader's clock stepped.
                let slope = line.slope;
                self.stats.steps += 1;
                self.restart();
                self.line = Some(Line {
                    x0: point.x,
                    y0: point.y,
                    slope,
                });
                self.state = State::Locking;
            } else {
                self.off_line = 0;
            }
        }
        self.points[self.next_point] = point;
        self.next_point = (self.next_point + 1) % POINTS;
        self.count = (self.count + 1).min(POINTS);
        let used = self.used_points();
        let slope = self.line.map_or(0.0, |l| l.slope);
        let Some(first) = fit(used, point.x, point.y, slope, |_| true) else {
            return false;
        };
        let line = fit(used, point.x, point.y, first.slope, |p| {
            p.y.saturating_sub(first.at(p.x)) >= -OUTLIER
        })
        .unwrap_or(first);
        self.line = Some(lift(used, line));
        if self.count >= LOCK_POINTS {
            self.state = State::Locked;
        }
        self.publish();
        true
    }

    fn used_points(&self) -> &[Point] {
        &self.points[..self.count.min(POINTS)]
    }

    /// Our Delay_Req left at monotonic `t3` and reached the leader at PTP `t4`.
    fn delay(&mut self, t3: i64, t4: i64) -> bool {
        let Some(line) = self.line.or_else(|| {
            self.clock.map(|c| Line {
                x0: c.at,
                y0: c.shift.saturating_sub(self.stats.delay_ns),
                slope: c.rate,
            })
        }) else {
            return false;
        };
        self.stats.delay_resps += 1;
        // (t4 - t3) - (t1 - t2) at t3: twice the delay, plus our send lag.
        let twice = t4.saturating_sub(t3).saturating_sub(line.at(t3));
        self.delays[self.delay_next] = twice;
        self.delay_next = (self.delay_next + 1) % DELAYS;
        self.delay_count = (self.delay_count + 1).min(DELAYS);
        let least = self.delays[..self.delay_count]
            .iter()
            .copied()
            .min()
            .unwrap_or(0);
        self.stats.delay_ns = (least / 2).clamp(0, MAX_DELAY);
        self.publish();
        true
    }

    /// The clock from the line and the delay.
    fn publish(&mut self) {
        if let Some(line) = self.line {
            self.clock = Some(Clock {
                at: line.x0,
                shift: line.y0.saturating_add(self.stats.delay_ns),
                rate: line.slope,
            });
        }
    }
}

#[cfg(test)]
mod tests;
