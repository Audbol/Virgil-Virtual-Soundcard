//! A small mDNS responder and browser, as sans-IO state machines.
//!
//! The rules come from `docs/protocol-facts.md` section 2 ([std] RFC 6762,
//! 6763). Time is in milliseconds, from any monotonic clock; the caller passes
//! it in. Feed every datagram received on 224.0.0.251:5353 to
//! [`Responder::handle`] and [`Browser::handle`], call `poll` when
//! `next_timeout` passes, and send whatever `pop_transmit` returns.
//!
//! Both use the heap; neither is on the audio path.
//!
//! What this leaves out, on purpose: simultaneous-probe tie-breaking (another
//! host probing the same name is ignored, and the conflict shows up when both
//! announce), NSEC records, the TC bit and duplicate-answer suppression.

use alloc::collections::VecDeque;
use alloc::string::String;
use alloc::vec::Vec;

use crate::dns::{
    self, check_wire_name, wire_eq, wire_labels, Message, MessageWriter, Name, RData, RDataOut,
    Section, Txt, CLASS_IN, CLASS_TOP_BIT, FLAGS_RESPONSE, MAX_LABEL, MAX_NAME, TYPE_A, TYPE_ANY,
    TYPE_PTR, TYPE_SRV, TYPE_TXT,
};
use crate::Error;

/// TTL of records that carry a host name (A, SRV).
pub const TTL_HOST: u32 = 120;
/// TTL of the other records (PTR, TXT).
pub const TTL_OTHER: u32 = 4500;
/// Largest message we send: within an Ethernet MTU, with room to spare.
pub const MAX_MESSAGE: usize = 1440;

const PROBE_INTERVAL: u64 = 250;
const PROBES: u8 = 3;
const ANNOUNCE_INTERVAL: u64 = 1000;
const ANNOUNCEMENTS: u8 = 2;
const LEGACY_TTL: u32 = 10;
/// A record is multicast at most once a second, except to defend a name.
const RATE_LIMIT: u64 = 1000;
const MAX_BROWSE_INTERVAL: u64 = 3_600_000;
const LOOKUP_TRIES: u8 = 4;
/// How long the browser waits before asking for records an answer pointed
/// to but did not carry: the rest of a burst of answers may bring them.
const LOOKUP_DELAY: u64 = 100;
const CLASS_ANY: u16 = 255;

// ---------------------------------------------------------------------------
// Shared pieces
// ---------------------------------------------------------------------------

/// An IPv4 address and port.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Endpoint {
    pub address: [u8; 4],
    pub port: u16,
}

/// Where a datagram goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Destination {
    /// 224.0.0.251:5353.
    Multicast,
    Unicast(Endpoint),
}

/// A datagram to send.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Transmit {
    pub to: Destination,
    pub packet: Vec<u8>,
}

/// Builds a wire name from text labels.
pub fn name(labels: &[&str]) -> Result<Vec<u8>, Error> {
    let mut out = Vec::new();
    for label in labels {
        if label.is_empty() || label.len() > MAX_LABEL {
            return Err(Error::BadValue);
        }
        out.push(label.len() as u8);
        out.extend_from_slice(label.as_bytes());
    }
    out.push(0);
    if out.len() > MAX_NAME {
        return Err(Error::BadValue);
    }
    Ok(out)
}

/// `labels` followed by `local`.
pub fn local_name(labels: &[&str]) -> Result<Vec<u8>, Error> {
    let mut all: Vec<&str> = labels.to_vec();
    all.push("local");
    name(&all)
}

/// The name, uncompressed, in a vector of its own.
pub fn owned_name(name: &Name<'_>) -> Vec<u8> {
    let mut out = [0u8; MAX_NAME];
    match name.to_wire(&mut out) {
        Ok(len) => out[..len].to_vec(),
        Err(_) => Vec::new(),
    }
}

/// `prefix` followed by the labels of `rest`.
fn prepend(prefix: &[u8], rest: &[u8]) -> Result<Vec<u8>, Error> {
    if prefix.is_empty() || prefix.len() > MAX_LABEL {
        return Err(Error::BadValue);
    }
    let mut out = Vec::with_capacity(1 + prefix.len() + rest.len());
    out.push(prefix.len() as u8);
    out.extend_from_slice(prefix);
    out.extend_from_slice(rest);
    check_wire_name(&out)?;
    Ok(out)
}

/// The first label of a wire name.
pub fn first_label(name: &[u8]) -> Option<&[u8]> {
    wire_labels(name).next()
}

/// Whether a wire name, without its first label, equals `parent`.
fn parent_eq(name: &[u8], parent: &[u8]) -> bool {
    match name.first() {
        Some(&len) if len != 0 => {
            let rest = name.get(1 + usize::from(len)..).unwrap_or(&[]);
            wire_eq(rest, parent)
        }
        _ => false,
    }
}

/// Record data we own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Data {
    A([u8; 4]),
    Ptr(Vec<u8>),
    Srv {
        priority: u16,
        weight: u16,
        port: u16,
        target: Vec<u8>,
    },
    /// Length-prefixed strings.
    Txt(Vec<u8>),
}

impl Data {
    /// The record type.
    pub fn rtype(&self) -> u16 {
        match self {
            Data::A(_) => TYPE_A,
            Data::Ptr(_) => TYPE_PTR,
            Data::Srv { .. } => TYPE_SRV,
            Data::Txt(_) => TYPE_TXT,
        }
    }

    /// The data in the form the writer takes.
    pub fn out(&self) -> RDataOut<'_> {
        match self {
            Data::A(address) => RDataOut::A(*address),
            Data::Ptr(target) => RDataOut::Ptr(target),
            Data::Srv {
                priority,
                weight,
                port,
                target,
            } => RDataOut::Srv {
                priority: *priority,
                weight: *weight,
                port: *port,
                target,
            },
            Data::Txt(strings) => RDataOut::Txt(strings),
        }
    }

    /// A copy of parsed data, for the types we keep.
    pub fn from_rdata(data: &RData<'_>) -> Option<Data> {
        Some(match data {
            RData::A(address) => Data::A(*address),
            RData::Ptr(target) => Data::Ptr(owned_name(target)),
            RData::Srv {
                priority,
                weight,
                port,
                target,
            } => Data::Srv {
                priority: *priority,
                weight: *weight,
                port: *port,
                target: owned_name(target),
            },
            RData::Txt(txt) => Data::Txt(txt.bytes().to_vec()),
            RData::Other(_) => return None,
        })
    }
}

/// A small, seedable random number generator (xorshift64*) for the delays
/// the RFC asks for. Not for anything secret.
#[derive(Clone, Debug)]
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Rng(if seed == 0 {
            0x9E37_79B9_7F4A_7C15
        } else {
            seed
        })
    }

    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// A number from `low` to `high`, both included.
    fn range(&mut self, low: u64, high: u64) -> u64 {
        low + self.next() % (high - low + 1)
    }
}

// ---------------------------------------------------------------------------
// Packing messages
// ---------------------------------------------------------------------------

/// A question: wire name, type, class.
type QuestionOut = (Vec<u8>, u16, u16);

/// What one message may carry: questions and records, the records given as
/// indices into the caller's record list.
#[derive(Clone, Debug, Default)]
struct Group {
    questions: Vec<QuestionOut>,
    answers: Vec<usize>,
    authorities: Vec<usize>,
    additionals: Vec<usize>,
}

/// How to write records.
#[derive(Clone, Copy, Debug)]
struct Style {
    id: u16,
    flags: u16,
    /// Cap TTLs (legacy unicast).
    ttl_cap: Option<u32>,
    /// TTL 0 for every record.
    goodbye: bool,
    /// Set cache flush on unique records.
    flush: bool,
}

/// A record to write: name, data, TTL and whether it is unique.
trait Source {
    fn record(&self, index: usize) -> (&[u8], &Data, u32, bool);
}

fn push_unique<T: PartialEq + Clone>(list: &mut Vec<T>, item: &T) {
    if !list.contains(item) {
        list.push(item.clone());
    }
}

fn write_groups(source: &impl Source, groups: &[Group], style: Style) -> Result<Vec<u8>, Error> {
    let mut questions: Vec<QuestionOut> = Vec::new();
    let mut answers = Vec::new();
    let mut authorities = Vec::new();
    let mut additionals = Vec::new();
    for group in groups {
        for q in &group.questions {
            if !questions
                .iter()
                .any(|(n, t, c)| (*t, *c) == (q.1, q.2) && wire_eq(n, &q.0))
            {
                questions.push(q.clone());
            }
        }
        group
            .answers
            .iter()
            .for_each(|i| push_unique(&mut answers, i));
        group
            .authorities
            .iter()
            .for_each(|i| push_unique(&mut authorities, i));
        group
            .additionals
            .iter()
            .for_each(|i| push_unique(&mut additionals, i));
    }
    additionals.retain(|i| !answers.contains(i));

    let mut buf = [0u8; MAX_MESSAGE];
    let mut writer = MessageWriter::new(&mut buf, style.id, style.flags)?;
    for (name, qtype, class) in &questions {
        writer.question(name, *qtype, *class)?;
    }
    for (section, list) in [
        (Section::Answer, &answers),
        (Section::Authority, &authorities),
        (Section::Additional, &additionals),
    ] {
        for &index in list {
            let (name, data, ttl, unique) = source.record(index);
            let ttl = match (style.goodbye, style.ttl_cap) {
                (true, _) => 0,
                (false, Some(cap)) => ttl.min(cap),
                (false, None) => ttl,
            };
            let class = if unique && style.flush {
                CLASS_IN | CLASS_TOP_BIT
            } else {
                CLASS_IN
            };
            writer.record(section, name, data.rtype(), class, ttl, &data.out())?;
        }
    }
    let len = writer.len();
    Ok(buf[..len].to_vec())
}

/// Packs groups into as few messages as fit in [`MAX_MESSAGE`], in order. A
/// group never spans two messages. A group too big for a message of its own
/// loses its additional records first; if it still does not fit, it is split
/// into one group per record (its questions go with the first). A single
/// record too big for any message is dropped.
fn pack(source: &impl Source, groups: Vec<Group>, style: Style) -> Vec<Vec<u8>> {
    let mut queue: VecDeque<Group> = groups.into();
    let mut messages = Vec::new();
    let mut current: Vec<Group> = Vec::new();
    let mut written: Option<Vec<u8>> = None;
    while let Some(group) = queue.pop_front() {
        current.push(group);
        if let Ok(packet) = write_groups(source, &current, style) {
            written = Some(packet);
            continue;
        }
        let group = current.pop().unwrap_or_default();
        if !current.is_empty() {
            // Close this message and try the group in a fresh one.
            messages.extend(written.take());
            current.clear();
            queue.push_front(group);
        } else if !group.additionals.is_empty() {
            queue.push_front(Group {
                additionals: Vec::new(),
                ..group
            });
        } else if group.answers.len() + group.authorities.len() > 1 {
            let mut questions = group.questions;
            let singles: Vec<Group> = group
                .answers
                .iter()
                .map(|&i| Group {
                    answers: alloc::vec![i],
                    ..Group::default()
                })
                .chain(group.authorities.iter().map(|&i| Group {
                    authorities: alloc::vec![i],
                    ..Group::default()
                }))
                .collect();
            for (n, mut single) in singles.into_iter().enumerate().rev() {
                if n == 0 {
                    single.questions = core::mem::take(&mut questions);
                }
                queue.push_front(single);
            }
        }
    }
    messages.extend(written);
    messages
}

// ---------------------------------------------------------------------------
// Responder
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    /// Added before [`Responder::start`].
    Idle,
    Probe {
        sent: u8,
        at: u64,
    },
    Announce {
        sent: u8,
        at: u64,
    },
    Ready,
    /// Someone else owns the name; we no longer answer for it.
    Conflict,
}

#[derive(Clone, Debug)]
struct Entry {
    name: Vec<u8>,
    data: Data,
    ttl: u32,
    unique: bool,
    phase: Phase,
    last_multicast: Option<u64>,
}

impl Entry {
    fn answers(&self) -> bool {
        matches!(self.phase, Phase::Announce { .. } | Phase::Ready)
    }
}

struct Entries<'a>(&'a [Entry]);

impl Source for Entries<'_> {
    fn record(&self, index: usize) -> (&[u8], &Data, u32, bool) {
        let entry = &self.0[index];
        (&entry.name, &entry.data, entry.ttl, entry.unique)
    }
}

/// Something the responder wants its owner to know.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// Another host answers for this unique name (a wire name) with other
    /// data. We stopped answering for it; publish under another name.
    Conflict(Vec<u8>),
}

#[derive(Clone, Debug)]
struct Pending {
    due: u64,
    /// Each answer with when it was asked for.
    answers: Vec<(usize, u64)>,
}

/// Publishes a host's address and its DNS-SD services.
#[derive(Clone)]
pub struct Responder {
    host: Vec<u8>,
    address: [u8; 4],
    entries: Vec<Entry>,
    started: bool,
    pending: Option<Pending>,
    rng: Rng,
    out: VecDeque<Transmit>,
    events: VecDeque<Event>,
}

impl Responder {
    /// A responder for host `<host>.local` at `address`. The host label is
    /// lower-cased: the SRV target must be the device's own host name in
    /// lower case. `seed` feeds the random delays.
    pub fn new(host: &str, address: [u8; 4], seed: u64) -> Result<Self, Error> {
        let host = local_name(&[&host.to_ascii_lowercase()])?;
        let mut responder = Responder {
            host: host.clone(),
            address,
            entries: Vec::new(),
            started: false,
            pending: None,
            rng: Rng::new(seed),
            out: VecDeque::new(),
            events: VecDeque::new(),
        };
        responder.push(host, Data::A(address), TTL_HOST, true, 0);
        Ok(responder)
    }

    /// The host name records point to, as a wire name.
    pub fn host(&self) -> &[u8] {
        &self.host
    }

    fn push(&mut self, name: Vec<u8>, data: Data, ttl: u32, unique: bool, now: u64) {
        let phase = if self.started {
            Phase::Probe { sent: 0, at: now }
        } else {
            Phase::Idle
        };
        self.entries.push(Entry {
            name,
            data,
            ttl,
            unique,
            phase,
            last_multicast: None,
        });
    }

    /// Publishes `<instance>.<service>.local` (service as labels, such as
    /// `["_netaudio-arc", "_udp"]`) on `port`, with TXT data `txt`
    /// (length-prefixed strings). After [`Responder::start`] the new records
    /// are probed and announced on their own.
    pub fn add_service(
        &mut self,
        instance: &str,
        service: &[&str],
        port: u16,
        txt: &[u8],
        now: u64,
    ) -> Result<(), Error> {
        Txt::parse(txt)?;
        let service = local_name(service)?;
        let instance = prepend(instance.as_bytes(), &service)?;
        if self
            .entries
            .iter()
            .any(|e| e.unique && wire_eq(&e.name, &instance))
        {
            return Err(Error::BadValue);
        }
        let at = now
            + if self.started {
                self.rng.range(0, PROBE_INTERVAL)
            } else {
                0
            };
        let enumeration = local_name(&["_services", "_dns-sd", "_udp"])?;
        let listed = self.entries.iter().any(|e| {
            wire_eq(&e.name, &enumeration)
                && matches!(&e.data, Data::Ptr(t) if wire_eq(t, &service))
        });
        if !listed {
            self.push(
                enumeration,
                Data::Ptr(service.clone()),
                TTL_OTHER,
                false,
                at,
            );
        }
        self.push(service, Data::Ptr(instance.clone()), TTL_OTHER, false, at);
        let srv = Data::Srv {
            priority: 0,
            weight: 0,
            port,
            target: self.host.clone(),
        };
        self.push(instance.clone(), srv, TTL_HOST, true, at);
        self.push(instance, Data::Txt(txt.to_vec()), TTL_OTHER, true, at);
        Ok(())
    }

    /// Replaces the TXT data of `<instance>.<service>.local` and announces
    /// it again, twice, with the cache-flush bit (RFC 6762 section 8.4), so
    /// other hosts' caches drop the old data while the instance stays
    /// published, where [`Responder::remove_service`] and
    /// [`Responder::add_service`] would withdraw it and probe it again.
    /// [`Error::BadValue`] if no such service is published.
    pub fn update_txt(
        &mut self,
        instance: &str,
        service: &[&str],
        txt: &[u8],
        now: u64,
    ) -> Result<(), Error> {
        Txt::parse(txt)?;
        let service = local_name(service)?;
        let instance = prepend(instance.as_bytes(), &service)?;
        let entry = self
            .entries
            .iter_mut()
            .find(|e| e.unique && wire_eq(&e.name, &instance) && matches!(e.data, Data::Txt(_)))
            .ok_or(Error::BadValue)?;
        if matches!(&entry.data, Data::Txt(old) if old.as_slice() == txt) {
            return Ok(());
        }
        entry.data = Data::Txt(txt.to_vec());
        if entry.answers() {
            entry.phase = Phase::Announce { sent: 0, at: now };
        }
        Ok(())
    }

    /// Whether `<instance>.<service>.local` is published and past its
    /// probes (being announced, or announced). A device holds the
    /// `b.<flow>` keys of a new multicast flow until its bund instance is,
    /// so receivers learn both at once.
    pub fn is_announced(&self, instance: &str, service: &[&str]) -> bool {
        let Ok(service) = local_name(service) else {
            return false;
        };
        let Ok(instance) = prepend(instance.as_bytes(), &service) else {
            return false;
        };
        self.entries.iter().any(|e| {
            e.unique && wire_eq(&e.name, &instance) && matches!(e.data, Data::Txt(_)) && e.answers()
        })
    }

    /// Publishes `name` (a wire name) as a unique A record of this host's
    /// address, probed first like the services. A device claims a
    /// multicast flow's group this way ([`crate::discovery::group_name`]);
    /// [`Event::Conflict`] with `name` means another host has it.
    pub fn add_alias(&mut self, name: &[u8], now: u64) -> Result<(), Error> {
        if self
            .entries
            .iter()
            .any(|e| e.unique && wire_eq(&e.name, name))
        {
            return Err(Error::BadValue);
        }
        let at = now
            + if self.started {
                self.rng.range(0, PROBE_INTERVAL)
            } else {
                0
            };
        self.push(name.to_vec(), Data::A(self.address), TTL_HOST, true, at);
        Ok(())
    }

    /// Withdraws an alias of [`Responder::add_alias`]: its record is sent
    /// once more with TTL 0. The host's own name stays.
    pub fn remove_alias(&mut self, name: &[u8]) {
        if wire_eq(name, &self.host) {
            return;
        }
        let doomed = |e: &Entry| wire_eq(&e.name, name) && matches!(e.data, Data::A(_));
        let goodbye: Vec<usize> = (0..self.entries.len())
            .filter(|&i| doomed(&self.entries[i]) && self.entries[i].answers())
            .collect();
        self.goodbye(&goodbye);
        self.entries.retain(|e| !doomed(e));
        self.pending = None;
    }

    /// Withdraws a service: its records are sent once more with TTL 0.
    pub fn remove_service(&mut self, instance: &str, service: &[&str]) -> Result<(), Error> {
        let service = local_name(service)?;
        let instance = prepend(instance.as_bytes(), &service)?;
        let doomed = |e: &Entry| {
            wire_eq(&e.name, &instance)
                || (wire_eq(&e.name, &service)
                    && matches!(&e.data, Data::Ptr(t) if wire_eq(t, &instance)))
        };
        let goodbye: Vec<usize> = (0..self.entries.len())
            .filter(|&i| doomed(&self.entries[i]) && self.entries[i].answers())
            .collect();
        self.goodbye(&goodbye);
        self.entries.retain(|e| !doomed(e));
        let still_used = self
            .entries
            .iter()
            .any(|e| wire_eq(&e.name, &service) && matches!(e.data, Data::Ptr(_)));
        if !still_used {
            self.entries
                .retain(|e| !matches!(&e.data, Data::Ptr(t) if wire_eq(t, &service)));
        }
        // Indices moved; a delayed answer is simply dropped.
        self.pending = None;
        Ok(())
    }

    /// Starts probing and announcing everything added so far.
    pub fn start(&mut self, now: u64) {
        if self.started {
            return;
        }
        self.started = true;
        let at = now + self.rng.range(0, PROBE_INTERVAL);
        for entry in &mut self.entries {
            if entry.phase == Phase::Idle {
                entry.phase = Phase::Probe { sent: 0, at };
            }
        }
    }

    /// Sends every published record with TTL 0 and forgets them all.
    pub fn shutdown(&mut self) {
        let all: Vec<usize> = (0..self.entries.len())
            .filter(|&i| self.entries[i].answers())
            .collect();
        self.goodbye(&all);
        self.entries.clear();
        self.pending = None;
        self.started = false;
    }

    fn goodbye(&mut self, indices: &[usize]) {
        let groups = indices
            .iter()
            .map(|&i| Group {
                answers: alloc::vec![i],
                ..Group::default()
            })
            .collect();
        let style = Style {
            id: 0,
            flags: FLAGS_RESPONSE,
            ttl_cap: None,
            goodbye: true,
            flush: true,
        };
        for packet in pack(&Entries(&self.entries), groups, style) {
            self.out.push_back(Transmit {
                to: Destination::Multicast,
                packet,
            });
        }
    }

    /// The next datagram to send.
    pub fn pop_transmit(&mut self) -> Option<Transmit> {
        self.out.pop_front()
    }

    /// The next event.
    pub fn pop_event(&mut self) -> Option<Event> {
        self.events.pop_front()
    }

    /// When [`Responder::poll`] next has work to do.
    pub fn next_timeout(&self) -> Option<u64> {
        let phases = self.entries.iter().filter_map(|e| match e.phase {
            Phase::Probe { at, .. } | Phase::Announce { at, .. } => Some(at),
            _ => None,
        });
        phases.chain(self.pending.as_ref().map(|p| p.due)).min()
    }

    /// Sends probes, announcements and delayed answers that are due.
    pub fn poll(&mut self, now: u64) {
        self.poll_probes(now);
        self.poll_announcements(now);
        if self.pending.as_ref().is_some_and(|p| p.due <= now) {
            if let Some(pending) = self.pending.take() {
                let mut ready = Vec::new();
                let mut later = Vec::new();
                for (i, asked) in pending.answers {
                    match self.entries.get(i).and_then(|e| e.last_multicast) {
                        // Gone out since it was asked for.
                        Some(t) if t >= asked => {}
                        Some(t) if now < t + RATE_LIMIT => later.push((i, asked)),
                        _ => ready.push(i),
                    }
                }
                if !ready.is_empty() {
                    self.send_answers(now, &ready, Destination::Multicast, None);
                }
                self.defer(&later, None);
            }
        }
    }

    /// Adds answers to the delayed ones, due at `due` or, for a record
    /// multicast less than a second ago, once the second has passed.
    fn defer(&mut self, answers: &[(usize, u64)], due: Option<u64>) {
        let held = answers
            .iter()
            .filter_map(|&(i, asked)| {
                let free = self.entries.get(i)?.last_multicast? + RATE_LIMIT;
                (free > asked).then_some(free)
            })
            .min();
        let Some(due) = due.into_iter().chain(held).min() else {
            return;
        };
        let pending = self.pending.get_or_insert(Pending {
            due,
            answers: Vec::new(),
        });
        pending.due = pending.due.min(due);
        for &(i, asked) in answers {
            if !pending.answers.iter().any(|&(j, _)| j == i) {
                pending.answers.push((i, asked));
            }
        }
    }

    fn poll_probes(&mut self, now: u64) {
        let mut probing = Vec::new();
        for (i, entry) in self.entries.iter_mut().enumerate() {
            if let Phase::Probe { sent, at } = entry.phase {
                if at > now {
                    continue;
                }
                if sent >= PROBES {
                    entry.phase = Phase::Announce { sent: 0, at: now };
                } else {
                    entry.phase = Phase::Probe {
                        sent: sent + 1,
                        at: now + PROBE_INTERVAL,
                    };
                    probing.push(i);
                }
            }
        }
        let mut groups: Vec<Group> = Vec::new();
        for &i in &probing {
            let entry = &self.entries[i];
            if !entry.unique {
                continue;
            }
            match groups
                .iter_mut()
                .find(|g| wire_eq(&g.questions[0].0, &entry.name))
            {
                Some(group) => group.authorities.push(i),
                None => groups.push(Group {
                    questions: alloc::vec![(entry.name.clone(), TYPE_ANY, CLASS_IN)],
                    authorities: alloc::vec![i],
                    ..Group::default()
                }),
            }
        }
        let style = Style {
            id: 0,
            flags: 0,
            ttl_cap: None,
            goodbye: false,
            flush: false,
        };
        for packet in pack(&Entries(&self.entries), groups, style) {
            self.out.push_back(Transmit {
                to: Destination::Multicast,
                packet,
            });
        }
    }

    fn poll_announcements(&mut self, now: u64) {
        let mut due = Vec::new();
        for (i, entry) in self.entries.iter_mut().enumerate() {
            if let Phase::Announce { sent, at } = entry.phase {
                if at <= now {
                    entry.phase = if sent + 1 >= ANNOUNCEMENTS {
                        Phase::Ready
                    } else {
                        Phase::Announce {
                            sent: sent + 1,
                            at: now + ANNOUNCE_INTERVAL,
                        }
                    };
                    due.push(i);
                }
            }
        }
        if !due.is_empty() {
            let groups = self.groups_by_name(&due);
            self.send_groups(now, groups, Destination::Multicast, None);
        }
    }

    /// One group per instance (its SRV and TXT, and the pointer to it if
    /// that is being sent too), so an instance's records travel together;
    /// any other record gets a group of its own.
    fn groups_by_name(&self, indices: &[usize]) -> Vec<Group> {
        let unique_name = |name: &[u8]| {
            indices
                .iter()
                .any(|&j| self.entries[j].unique && wire_eq(&self.entries[j].name, name))
        };
        let mut groups: Vec<(Option<Vec<u8>>, Group)> = Vec::new();
        for &i in indices {
            let entry = &self.entries[i];
            let key = match &entry.data {
                _ if entry.unique => Some(&entry.name),
                Data::Ptr(target) if unique_name(target) => Some(target),
                _ => None,
            };
            let found = key.and_then(|key| {
                groups
                    .iter_mut()
                    .find(|(k, _)| k.as_ref().is_some_and(|k| wire_eq(k, key)))
            });
            match found {
                Some((_, group)) => group.answers.push(i),
                None => groups.push((
                    key.cloned(),
                    Group {
                        answers: alloc::vec![i],
                        ..Group::default()
                    },
                )),
            }
        }
        groups.into_iter().map(|(_, g)| g).collect()
    }

    /// Records that go along with an answer: SRV, TXT and address for a PTR,
    /// the address for an SRV.
    fn additionals_for(&self, index: usize) -> Vec<usize> {
        let mut out = Vec::new();
        let add_named = |out: &mut Vec<usize>, name: &[u8], rtype: Option<u16>| {
            for (i, e) in self.entries.iter().enumerate() {
                if e.answers()
                    && wire_eq(&e.name, name)
                    && rtype.map_or(true, |t| t == e.data.rtype())
                {
                    push_unique(out, &i);
                }
            }
        };
        match &self.entries[index].data {
            Data::Ptr(target) => {
                add_named(&mut out, target, Some(TYPE_SRV));
                add_named(&mut out, target, Some(TYPE_TXT));
                let targets: Vec<Vec<u8>> = out
                    .iter()
                    .filter_map(|&i| match &self.entries[i].data {
                        Data::Srv { target, .. } => Some(target.clone()),
                        _ => None,
                    })
                    .collect();
                for host in targets {
                    add_named(&mut out, &host, Some(TYPE_A));
                }
            }
            Data::Srv { target, .. } => add_named(&mut out, target, Some(TYPE_A)),
            _ => {}
        }
        out
    }

    fn send_answers(
        &mut self,
        now: u64,
        answers: &[usize],
        to: Destination,
        legacy: Option<(u16, &[QuestionOut])>,
    ) {
        let mut groups: Vec<Group> = answers
            .iter()
            .map(|&i| Group {
                answers: alloc::vec![i],
                additionals: self.additionals_for(i),
                ..Group::default()
            })
            .collect();
        if let (Some((_, questions)), Some(first)) = (legacy, groups.first_mut()) {
            first.questions = questions.to_vec();
        }
        self.send_groups(now, groups, to, legacy.map(|(id, _)| id));
    }

    fn send_groups(
        &mut self,
        now: u64,
        groups: Vec<Group>,
        to: Destination,
        legacy_id: Option<u16>,
    ) {
        if to == Destination::Multicast {
            for group in &groups {
                for &i in group.answers.iter().chain(&group.additionals) {
                    self.entries[i].last_multicast = Some(now);
                }
            }
        }
        let style = Style {
            id: legacy_id.unwrap_or(0),
            flags: FLAGS_RESPONSE,
            ttl_cap: legacy_id.map(|_| LEGACY_TTL),
            goodbye: false,
            flush: legacy_id.is_none(),
        };
        let mut packets = pack(&Entries(&self.entries), groups, style);
        if legacy_id.is_some() {
            // A legacy querier reads one reply.
            packets.truncate(1);
        }
        for packet in packets {
            self.out.push_back(Transmit { to, packet });
        }
    }

    /// Handles a datagram received on the mDNS port from `from`.
    pub fn handle(&mut self, now: u64, packet: &[u8], from: Endpoint) {
        let Ok(message) = Message::parse(packet) else {
            return;
        };
        if message.is_response() {
            self.check_conflicts(now, &message);
        } else {
            self.answer(now, &message, from);
        }
    }

    fn answer(&mut self, now: u64, query: &Message<'_>, from: Endpoint) {
        let legacy = from.port != dns::PORT;
        let probe = query.authorities().next().is_some();
        let mut answers: Vec<usize> = Vec::new();
        let mut all_unicast = true;
        let mut questions = Vec::new();
        for q in query.questions() {
            if q.class != CLASS_IN && q.class != CLASS_ANY {
                continue;
            }
            all_unicast &= q.unicast;
            let mut matched = false;
            for (i, e) in self.entries.iter().enumerate() {
                if e.answers()
                    && (q.qtype == TYPE_ANY || q.qtype == e.data.rtype())
                    && q.name.eq_wire(&e.name)
                {
                    push_unique(&mut answers, &i);
                    matched = true;
                }
            }
            if legacy && matched {
                questions.push((owned_name(&q.name), q.qtype, q.class));
            }
        }
        // Known-answer suppression.
        answers.retain(|&i| {
            let e = &self.entries[i];
            let out = e.data.out();
            !query.answers().any(|r| {
                r.rtype == e.data.rtype()
                    && r.ttl >= e.ttl / 2
                    && r.name.eq_wire(&e.name)
                    && r.data_eq(&out)
            })
        });
        if answers.is_empty() {
            return;
        }
        if legacy {
            self.send_answers(
                now,
                &answers,
                Destination::Unicast(from),
                Some((query.id, &questions)),
            );
            return;
        }
        if all_unicast {
            self.send_answers(now, &answers, Destination::Unicast(from), None);
            return;
        }
        if !probe {
            // A record goes out at most once a second (RFC 6762 §6). One
            // asked for again sooner waits for the second to pass rather
            // than being left out: released Virgil asks twice within half a
            // second and does not use the first answer
            // (`docs/protocol-facts.md` section 2).
            let mut held = Vec::new();
            answers.retain(|&i| match self.entries[i].last_multicast {
                Some(t) if now < t + RATE_LIMIT => {
                    held.push((i, now));
                    false
                }
                _ => true,
            });
            self.defer(&held, None);
        }
        if answers.is_empty() {
            return;
        }
        if answers.iter().all(|&i| self.entries[i].unique) {
            self.send_answers(now, &answers, Destination::Multicast, None);
            return;
        }
        let delay = self.rng.range(20, 120);
        let answers: Vec<(usize, u64)> = answers.iter().map(|&i| (i, now)).collect();
        match &mut self.pending {
            // Joins the answers already waiting, as before.
            Some(pending) => {
                for &(i, asked) in &answers {
                    if !pending.answers.iter().any(|&(j, _)| j == i) {
                        pending.answers.push((i, asked));
                    }
                }
            }
            None => self.defer(&answers, Some(now + delay)),
        }
    }

    fn check_conflicts(&mut self, now: u64, response: &Message<'_>) {
        for record in response.records() {
            if record.ttl == 0 || record.class != CLASS_IN {
                continue;
            }
            let Some(index) = self
                .entries
                .iter()
                .position(|e| e.unique && record.name.eq_wire(&e.name))
            else {
                continue;
            };
            let name = self.entries[index].name.clone();
            let same_name = |e: &&Entry| e.unique && wire_eq(&e.name, &name);
            // Our own records, looped back or echoed, are not a conflict.
            let ours = self
                .entries
                .iter()
                .filter(same_name)
                .any(|e| record.rtype == e.data.rtype() && record.data_eq(&e.data.out()));
            if ours {
                continue;
            }
            let probing = self
                .entries
                .iter()
                .filter(same_name)
                .any(|e| matches!(e.phase, Phase::Probe { .. }));
            let clashes = self
                .entries
                .iter()
                .filter(same_name)
                .any(|e| e.data.rtype() == record.rtype);
            if probing {
                // While probing, any record of the name from someone else is
                // a conflict.
                // So are the pointers to it: we must not advertise an
                // instance we do not own.
                for e in &mut self.entries {
                    let points_here = matches!(&e.data, Data::Ptr(t) if wire_eq(t, &name));
                    if wire_eq(&e.name, &name) || points_here {
                        e.phase = Phase::Conflict;
                    }
                }
                self.events.push_back(Event::Conflict(name));
            } else if clashes {
                // Published and contradicted: probe again; if the other host
                // still answers, that is a conflict.
                for e in self.entries.iter_mut().filter(|e| wire_eq(&e.name, &name)) {
                    if e.phase != Phase::Conflict {
                        e.phase = Phase::Probe { sent: 0, at: now };
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Browser
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct Browse {
    service: Vec<u8>,
    interval: u64,
    next: u64,
}

#[derive(Clone, Debug)]
struct Lookup {
    name: Vec<u8>,
    rtype: u16,
    next: u64,
    tries: u8,
}

#[derive(Clone, Debug)]
struct Cached {
    name: Vec<u8>,
    data: Data,
    ttl: u32,
    received: u64,
    /// Refresh queries sent since the record was last received.
    refreshes: u8,
    /// Extra percent (0..=2) added to each refresh point.
    jitter: u64,
}

impl Cached {
    fn expires(&self) -> u64 {
        self.received + u64::from(self.ttl) * 1000
    }

    /// When to ask again: at 80, 85, 90 and 95 % of the TTL.
    fn refresh_at(&self) -> Option<u64> {
        if self.refreshes >= 4 || self.ttl <= 1 {
            return None;
        }
        let percent = 80 + 5 * u64::from(self.refreshes) + self.jitter;
        Some(self.received + u64::from(self.ttl) * 10 * percent)
    }
}

/// Cached records as known answers: with the TTL they have left.
struct CacheSource<'a> {
    cache: &'a [Cached],
    now: u64,
}

impl Source for CacheSource<'_> {
    fn record(&self, index: usize) -> (&[u8], &Data, u32, bool) {
        let c = &self.cache[index];
        let age = u32::try_from(self.now.saturating_sub(c.received) / 1000).unwrap_or(u32::MAX);
        (&c.name, &c.data, c.ttl.saturating_sub(age).max(1), false)
    }
}

/// A service instance, as far as it is resolved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Instance {
    /// The full instance name (wire form).
    pub name: Vec<u8>,
    /// The instance label as text (invalid UTF-8 replaced).
    pub label: String,
    /// SRV target host (wire form) and port.
    pub host: Option<Vec<u8>>,
    pub port: Option<u16>,
    /// The host's IPv4 address.
    pub address: Option<[u8; 4]>,
    /// TXT data: length-prefixed strings.
    pub txt: Option<Vec<u8>>,
}

impl Instance {
    /// Whether host, port, address and TXT are all known.
    pub fn is_resolved(&self) -> bool {
        self.host.is_some() && self.port.is_some() && self.address.is_some() && self.txt.is_some()
    }

    /// The TXT strings, if known.
    pub fn txt(&self) -> Option<Txt<'_>> {
        Txt::parse(self.txt.as_deref()?).ok()
    }
}

/// Browses for DNS-SD services and resolves their instances.
#[derive(Clone)]
pub struct Browser {
    browses: Vec<Browse>,
    lookups: Vec<Lookup>,
    cache: Vec<Cached>,
    rng: Rng,
    out: VecDeque<Transmit>,
}

impl Browser {
    /// A browser; `seed` feeds the random delays.
    pub fn new(seed: u64) -> Self {
        Browser {
            browses: Vec::new(),
            lookups: Vec::new(),
            cache: Vec::new(),
            rng: Rng::new(seed),
            out: VecDeque::new(),
        }
    }

    /// Starts browsing a service type, such as `["_netaudio-chan", "_udp"]`.
    /// The first question goes out after 20–120 ms, the next ones at
    /// doubling intervals from one second up to an hour.
    pub fn browse(&mut self, service: &[&str], now: u64) -> Result<(), Error> {
        let service = local_name(service)?;
        if !self.browses.iter().any(|b| wire_eq(&b.service, &service)) {
            let next = now + self.rng.range(20, 120);
            self.browses.push(Browse {
                service,
                interval: 1000,
                next,
            });
        }
        Ok(())
    }

    /// Asks for the SRV and TXT of one instance (wire name) without
    /// browsing its service, the way a receiver resolves a subscription.
    pub fn resolve(&mut self, instance: &[u8], now: u64) -> Result<(), Error> {
        check_wire_name(instance)?;
        self.want(instance, TYPE_SRV, now);
        self.want(instance, TYPE_TXT, now);
        Ok(())
    }

    fn cached(&self, name: &[u8], rtype: u16) -> bool {
        self.cache
            .iter()
            .any(|c| c.data.rtype() == rtype && wire_eq(&c.name, name))
    }

    fn want(&mut self, name: &[u8], rtype: u16, now: u64) {
        if self.cached(name, rtype)
            || self
                .lookups
                .iter()
                .any(|l| l.rtype == rtype && wire_eq(&l.name, name))
        {
            return;
        }
        self.lookups.push(Lookup {
            name: name.to_vec(),
            rtype,
            next: now,
            tries: 0,
        });
    }

    /// The next datagram to send.
    pub fn pop_transmit(&mut self) -> Option<Transmit> {
        self.out.pop_front()
    }

    /// When [`Browser::poll`] next has work to do.
    pub fn next_timeout(&self) -> Option<u64> {
        let browses = self.browses.iter().map(|b| b.next);
        let lookups = self.lookups.iter().map(|l| l.next);
        let cache = self
            .cache
            .iter()
            .flat_map(|c| [Some(c.expires()), c.refresh_at()])
            .flatten();
        browses.chain(lookups).chain(cache).min()
    }

    fn relevant(&self, name: &Name<'_>, rtype: u16) -> bool {
        let browsed = |skip: usize| {
            self.browses
                .iter()
                .any(|b| name.suffix_eq_wire(skip, &b.service))
        };
        let wanted = self
            .lookups
            .iter()
            .any(|l| l.rtype == rtype && name.eq_wire(&l.name));
        // A record we hold: its updates and goodbyes (a channel's TXT
        // gains `b.<flow>` when its device makes a multicast flow).
        let held = self
            .cache
            .iter()
            .any(|c| c.data.rtype() == rtype && name.eq_wire(&c.name));
        wanted
            || held
            || match rtype {
                TYPE_PTR => browsed(0),
                TYPE_SRV | TYPE_TXT => {
                    browsed(1)
                        || self
                            .cache
                            .iter()
                            .any(|c| matches!(&c.data, Data::Ptr(t) if name.eq_wire(t)))
                }
                TYPE_A => self
                    .cache
                    .iter()
                    .any(|c| matches!(&c.data, Data::Srv { target, .. } if name.eq_wire(target))),
                _ => false,
            }
    }

    /// Handles a datagram received on the mDNS port.
    pub fn handle(&mut self, now: u64, packet: &[u8]) {
        let Ok(message) = Message::parse(packet) else {
            return;
        };
        if !message.is_response() {
            return;
        }
        let mut added = Vec::new();
        // Pointers first, then what they point to, then addresses: a
        // record is wanted if an earlier one in the message points to it.
        for rtype in [TYPE_PTR, TYPE_SRV, TYPE_TXT, TYPE_A] {
            for record in message.records().filter(|r| r.rtype == rtype) {
                if record.class != CLASS_IN || !self.relevant(&record.name, rtype) {
                    continue;
                }
                let Some(data) = Data::from_rdata(&record.data) else {
                    continue;
                };
                let name = owned_name(&record.name);
                if self.insert(
                    now,
                    name.clone(),
                    data.clone(),
                    record.ttl,
                    record.cache_flush,
                ) {
                    added.push((name, data));
                }
            }
        }
        // Ask for what the new records point to but did not come with.
        for (name, data) in added {
            match data {
                Data::Ptr(instance) => {
                    if self.browses.iter().any(|b| wire_eq(&b.service, &name)) {
                        self.want(&instance, TYPE_SRV, now + LOOKUP_DELAY);
                        self.want(&instance, TYPE_TXT, now + LOOKUP_DELAY);
                    }
                }
                Data::Srv { target, .. } => self.want(&target, TYPE_A, now + LOOKUP_DELAY),
                _ => {}
            }
        }
    }

    /// Caches a record; returns whether it is live (not a goodbye).
    fn insert(&mut self, now: u64, name: Vec<u8>, data: Data, ttl: u32, flush: bool) -> bool {
        let rtype = data.rtype();
        self.lookups
            .retain(|l| !(l.rtype == rtype && wire_eq(&l.name, &name)));
        if ttl == 0 {
            // A goodbye: forget the record in one second.
            for c in &mut self.cache {
                if c.data == data && wire_eq(&c.name, &name) {
                    c.ttl = 1;
                    c.received = now;
                    c.refreshes = 4;
                }
            }
            return false;
        }
        if flush {
            self.cache.retain(|c| {
                !(c.data.rtype() == rtype
                    && c.data != data
                    && c.received + 1000 <= now
                    && wire_eq(&c.name, &name))
            });
        }
        let jitter = self.rng.range(0, 2);
        match self
            .cache
            .iter_mut()
            .find(|c| c.data == data && wire_eq(&c.name, &name))
        {
            Some(c) => {
                c.ttl = ttl;
                c.received = now;
                c.refreshes = 0;
            }
            None => self.cache.push(Cached {
                name,
                data,
                ttl,
                received: now,
                refreshes: 0,
                jitter,
            }),
        }
        true
    }

    /// Expires old records and sends due questions.
    pub fn poll(&mut self, now: u64) {
        self.cache.retain(|c| c.expires() > now);
        let mut questions: Vec<(Vec<u8>, u16)> = Vec::new();
        let mut ask = |name: &[u8], rtype: u16| {
            if !questions
                .iter()
                .any(|(n, t)| *t == rtype && wire_eq(n, name))
            {
                questions.push((name.to_vec(), rtype));
            }
        };
        for browse in &mut self.browses {
            if browse.next <= now {
                ask(&browse.service, TYPE_PTR);
                browse.next = now + browse.interval;
                browse.interval = (browse.interval * 2).min(MAX_BROWSE_INTERVAL);
            }
        }
        for c in &mut self.cache {
            if c.refresh_at().is_some_and(|at| at <= now) {
                ask(&c.name, c.data.rtype());
                c.refreshes += 1;
            }
        }
        for l in &mut self.lookups {
            if l.next <= now && l.tries < LOOKUP_TRIES {
                ask(&l.name, l.rtype);
                l.tries += 1;
                l.next = now + (1000 << l.tries);
            }
        }
        // Give up a lookup once its last question has gone unanswered.
        self.lookups
            .retain(|l| l.tries < LOOKUP_TRIES || l.next > now);
        if questions.is_empty() {
            return;
        }
        // Known answers: the pointers we hold with more than half their
        // TTL left.
        let mut groups: Vec<Group> = Vec::new();
        for (name, rtype) in questions {
            let known = if rtype == TYPE_PTR {
                (0..self.cache.len())
                    .filter(|&i| {
                        let c = &self.cache[i];
                        c.data.rtype() == TYPE_PTR
                            && wire_eq(&c.name, &name)
                            && c.received + u64::from(c.ttl) * 500 > now
                    })
                    .collect()
            } else {
                Vec::new()
            };
            groups.push(Group {
                questions: alloc::vec![(name, rtype, CLASS_IN)],
                answers: known,
                ..Group::default()
            });
        }
        let style = Style {
            id: 0,
            flags: 0,
            ttl_cap: None,
            goodbye: false,
            flush: false,
        };
        let source = CacheSource {
            cache: &self.cache,
            now,
        };
        // Known answers that do not fit in one message with their question
        // are left out: as many as fit go along.
        let groups = groups
            .into_iter()
            .map(|mut group| {
                let fits =
                    |g: &Group| write_groups(&source, core::slice::from_ref(g), style).is_ok();
                if !fits(&group) {
                    let all = core::mem::take(&mut group.answers);
                    let (mut low, mut high) = (0, all.len());
                    while low < high {
                        let mid = (low + high).div_ceil(2);
                        group.answers = all[..mid].to_vec();
                        if fits(&group) {
                            low = mid;
                        } else {
                            high = mid - 1;
                        }
                    }
                    group.answers = all[..low].to_vec();
                }
                group
            })
            .collect();
        for packet in pack(&source, groups, style) {
            self.out.push_back(Transmit {
                to: Destination::Multicast,
                packet,
            });
        }
    }

    /// The instances of a browsed service seen so far.
    pub fn instances(&self, service: &[&str]) -> Vec<Instance> {
        let Ok(service) = local_name(service) else {
            return Vec::new();
        };
        let mut out: Vec<Instance> = Vec::new();
        for c in &self.cache {
            if let Data::Ptr(instance) = &c.data {
                if wire_eq(&c.name, &service) && !out.iter().any(|i| wire_eq(&i.name, instance)) {
                    out.push(self.instance(instance));
                }
            }
        }
        out
    }

    /// What is known about one instance (wire name).
    pub fn instance(&self, name: &[u8]) -> Instance {
        let label = String::from_utf8_lossy(first_label(name).unwrap_or(&[])).into_owned();
        let mut instance = Instance {
            name: name.to_vec(),
            label,
            host: None,
            port: None,
            address: None,
            txt: None,
        };
        for c in self.cache.iter().filter(|c| wire_eq(&c.name, name)) {
            match &c.data {
                Data::Srv { port, target, .. } => {
                    instance.host = Some(target.clone());
                    instance.port = Some(*port);
                }
                Data::Txt(txt) => instance.txt = Some(txt.clone()),
                _ => {}
            }
        }
        if let Some(host) = &instance.host {
            instance.address = self.cache.iter().find_map(|c| match c.data {
                Data::A(address) if wire_eq(&c.name, host) => Some(address),
                _ => None,
            });
        }
        instance
    }

    /// Instances whose name, without its first label, is `parent` (a wire
    /// name): used to find a device's channels.
    pub fn instances_under(&self, parent: &[u8]) -> Vec<Instance> {
        let mut names: Vec<Vec<u8>> = Vec::new();
        for c in &self.cache {
            let candidate = match &c.data {
                Data::Ptr(instance) => instance,
                Data::Srv { .. } | Data::Txt(_) => &c.name,
                Data::A(_) => continue,
            };
            if parent_eq(candidate, parent) && !names.iter().any(|n| wire_eq(n, candidate)) {
                names.push(candidate.clone());
            }
        }
        names.iter().map(|n| self.instance(n)).collect()
    }
}

#[cfg(test)]
mod tests;
